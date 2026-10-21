use super::*;

pub(super) const DEFAULT_GLOBAL_STOP_HOTKEY: &str = "Ctrl+Alt+Esc";

pub(super) const DATA_CHANGED_EVENT: &str = "sidecar://data-changed";

pub(super) const AGENT_RUN_ERROR_EVENT: &str = "sidecar://agent-run-error";

pub(super) const AGENT_COMPLETION_ERROR_EVENT: &str = "sidecar://agent-completion-error";

pub(super) const AGENT_RUN_STATE_EVENT: &str = "sidecar://agent-run-state";

pub(super) const MCP_STATE_EVENT: &str = "sidecar://mcp-state";

pub(super) const CONTEXT_RECOVERY_EVENT: &str = "sidecar://context-recovery";

pub(super) const SESSION_START_EVENT: &str = "sidecar://session-start";

pub(super) const NODE_INSTALL_PROGRESS_EVENT: &str = "sidecar://node-install-progress";

pub const EXE_DIR_VAR: &str = "${exe_dir}";

pub(super) const DEFAULT_SESSION_PAGE_SIZE: usize = 10;

pub(super) const MAX_PROVIDER_ICON_BYTES: usize = 128 * 1024;

pub(super) const MAX_PROVIDER_ICON_DIMENSION: u32 = 256;

pub(super) static DESKTOP_SETTINGS_WRITE_LOCK: Mutex<()> = Mutex::const_new(());

pub(super) fn provider_icon_data_url(data: &[u8], media_type: &str) -> Option<String> {
    if data.is_empty() {
        return None;
    }
    let media_type = match media_type {
        "image/png" | "image/jpeg" | "image/webp" => media_type,
        _ => return None,
    };
    Some(format!(
        "data:{media_type};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(data)
    ))
}

pub(super) fn provider_icon_from_data_url(
    data_url: Option<&str>,
) -> anyhow::Result<(Vec<u8>, String)> {
    let Some(data_url) = data_url.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok((Vec::new(), String::new()));
    };
    let (header, encoded) = data_url
        .split_once(',')
        .context("Provider icon must be a base64 data URL")?;
    let (media_type, format) = match header {
        "data:image/png;base64" => ("image/png", ImageFormat::Png),
        "data:image/jpeg;base64" => ("image/jpeg", ImageFormat::Jpeg),
        "data:image/webp;base64" => ("image/webp", ImageFormat::WebP),
        _ => bail!("Provider icon must be a PNG, JPEG, or WebP image"),
    };
    let data = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .context("Provider icon is not valid base64")?;
    if data.len() > MAX_PROVIDER_ICON_BYTES {
        bail!("Provider icon must be 128 KiB or smaller");
    }
    let image = image::load_from_memory_with_format(&data, format)
        .context("Provider icon could not be decoded")?;
    let (width, height) = image.dimensions();
    if width > MAX_PROVIDER_ICON_DIMENSION || height > MAX_PROVIDER_ICON_DIMENSION {
        bail!("Provider icon must be at most 256 by 256 pixels");
    }
    Ok((data, media_type.to_string()))
}

pub(super) fn empty_json_object() -> Value {
    Value::Object(Map::new())
}

pub async fn save_desktop_settings(request: SaveDesktopSettingsRequest) -> Result<(), String> {
    let _write_guard = DESKTOP_SETTINGS_WRITE_LOCK.lock().await;
    let mut settings = load_desktop_settings()
        .await
        .map_err(format_command_error)?;
    settings.data_home = optional_config_path(&request.data_home).map_err(format_command_error)?;
    settings.log_dir =
        optional_config_path(&request.log_directory).map_err(format_command_error)?;
    settings.global_stop_hotkey = optional_string(&request.global_stop_hotkey);
    if !matches!(request.session_page_size, 10 | 20 | 50) {
        return Err("Session page size must be 10, 20, or 50".to_string());
    }
    settings.session_page_size = Some(request.session_page_size);
    settings.workspace_openers =
        Some(normalize_workspace_openers(request.workspace_openers).map_err(format_command_error)?);
    write_desktop_settings(&settings)
        .await
        .map_err(format_command_error)?;
    // The follow-up overview load calls `core_service(...)`, which rebuilds
    // the cached service when the configured data home changed.
    Ok(())
}

pub async fn load_sidecar_window_state() -> Result<SidecarWindowSettings, String> {
    let settings = load_desktop_settings()
        .await
        .map_err(format_command_error)?;
    Ok(settings.sidecar_window.unwrap_or_default())
}

pub async fn save_sidecar_window_state(
    request: SaveSidecarWindowStateRequest,
) -> Result<(), String> {
    save_sidecar_window_state_patch(request.state)
        .await
        .map_err(format_command_error)
}

pub async fn load_session_page_size() -> Result<usize, String> {
    let settings = load_desktop_settings()
        .await
        .map_err(format_command_error)?;
    Ok(effective_session_page_size(&settings))
}

pub async fn save_sidecar_window_state_patch(state: SidecarWindowSettings) -> anyhow::Result<()> {
    let _write_guard = DESKTOP_SETTINGS_WRITE_LOCK.lock().await;
    let mut settings = load_desktop_settings().await?;
    let mut window = settings.sidecar_window.unwrap_or_default();
    merge_sidecar_window_state(&mut window, state);
    settings.sidecar_window = Some(window);
    write_desktop_settings(&settings).await?;
    Ok(())
}

pub fn normalize_config_path(request: NormalizeConfigPathRequest) -> Result<String, String> {
    Ok(path_to_config_string(
        config_path_to_absolute(&request.path).map_err(format_command_error)?,
    ))
}

pub fn format_command_error(error: anyhow::Error) -> String {
    format!("{error:#}")
}

pub(super) fn append_stream_preview_chunk(
    value: &Value,
    text: &mut String,
    reasoning: &mut String,
) {
    if let Some(text_value) = value
        .get("Text")
        .and_then(|value| value.get("text"))
        .and_then(Value::as_str)
    {
        text.push_str(text_value);
        return;
    }

    if let Some(reasoning_value) = value
        .get("ReasoningDelta")
        .and_then(|value| value.get("reasoning"))
        .and_then(Value::as_str)
    {
        reasoning.push_str(reasoning_value);
        return;
    }

    // [DIAG] help us see when a chunk falls through both branches —
    // the sidecar's stream preview historically went silent because
    // a chunk shape didn't match either of the two known enum
    // variants. Print the JSON the first few times so we can spot a
    // surprise field name like `content` or `delta`.
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if n < 5 {
        eprintln!("[stream preview] unrecognized chunk shape: {value}");
    }
}

pub(super) fn build_user_input(
    text: String,
    attachments: &[SendUserAttachment],
    reference_prompt: Option<&str>,
) -> anyhow::Result<Vec<UserContent>> {
    let mut parts = Vec::new();
    if let Some(combined) = compose_user_text(&text, reference_prompt) {
        parts.push(UserContent::text(combined));
    }

    for attachment in attachments {
        match attachment.source.as_str() {
            "path" => push_path_attachment(&mut parts, attachment)?,
            "clipboard" => push_raw_attachment(&mut parts, attachment)?,
            other => bail!("unsupported attachment source: {other}"),
        }
    }

    if parts.is_empty() {
        bail!("input must contain visible content");
    }
    Ok(parts)
}

pub(super) fn compose_user_text(text: &str, reference_prompt: Option<&str>) -> Option<String> {
    let text = text.trim();
    let reference_prompt = reference_prompt
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match (text.is_empty(), reference_prompt) {
        (true, None) => None,
        (true, Some(reference_prompt)) => Some(reference_prompt.to_string()),
        (false, Some(reference_prompt)) => Some(format!("{text}\n\n{reference_prompt}")),
        (false, None) => Some(text.to_string()),
    }
}

pub(super) const MAX_USER_REFERENCES: usize = 12;

/// Convert a `Message::User` whose pieces are `UserContent::ToolResult`
/// into the `result_text` string we hand the renderer.
///
/// The renderer's `ToolInspectorDialog` expects a single textual payload,
/// but `ToolResult.content` may contain several `ToolResultContent` values and
/// include structured JSON and `Image` segments alongside (or instead
/// of) `Text`. We join every segment in order; image segments get an
/// `[image]` placeholder so the modal can show "this tool returned an
/// image" without us having to hydrate the base64 bytes here.
pub(super) fn tool_result_message_text(message: &Message) -> Option<String> {
    let Message::User { content, .. } = message else {
        return None;
    };
    let mut out = String::new();
    for piece in content.iter() {
        match piece {
            UserContent::ToolResult(result) => {
                if !out.is_empty() {
                    out.push('\n');
                }
                append_tool_result_content(&mut out, &result.content);
            }
            _ => {
                // Schema guarantees the row carries only ToolResult
                // pieces when `user_content_type == tool_result`, but be
                // defensive: skip foreign content rather than surface
                // user text through the tool-result modal.
            }
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

pub(super) async fn read_optional_text(path: &Path) -> anyhow::Result<String> {
    if tokio::fs::try_exists(path).await? {
        Ok(tokio::fs::read_to_string(path).await?)
    } else {
        Ok(String::new())
    }
}

pub async fn session_workspace_path(session_id: &str) -> anyhow::Result<PathBuf> {
    let session_id = session_id.trim();
    if session_id.is_empty() {
        anyhow::bail!("Select a session first");
    }
    let settings = load_desktop_settings().await?;
    let data_home_root = data_home_from_settings(&settings)?;
    let service = CoreService::new(data_home_root).await?;
    let summaries = service.get_sessions(QuerySessionReq::default()).await?;
    let Some(session) = summaries
        .into_iter()
        .find(|summary| summary.session.id == session_id)
    else {
        anyhow::bail!("Session was not found: {session_id}");
    };
    let workspace = session.session.workspace_path.trim();
    if workspace.is_empty() {
        anyhow::bail!("This session has no workspace path");
    }
    let path = PathBuf::from(workspace);
    if !tokio::fs::try_exists(&path).await? {
        anyhow::bail!("Workspace does not exist: {}", path.display());
    }
    Ok(path)
}

pub(super) fn default_workspace_openers() -> WorkspaceOpenersSettings {
    let mut items = vec![WorkspaceOpenerSettings {
        id: "file-manager".to_string(),
        label: "File Explorer".to_string(),
        kind: "fileManager".to_string(),
        command: String::new(),
        args: Vec::new(),
        icon: "folder".to_string(),
        enabled: true,
    }];

    #[cfg(target_os = "windows")]
    {
        items.extend([
            workspace_command_opener(
                "terminal",
                "Terminal",
                "wt.exe",
                &["-d", "{workspace}"],
                "terminal",
            ),
            workspace_command_opener("vscode", "VS Code", "code", &["{workspace}"], "code"),
            workspace_command_opener("zed", "Zed", "zed", &["{workspace}"], "code"),
            workspace_command_opener("wsl", "WSL", "wsl.exe", &["--cd", "{workspace}"], "linux"),
        ]);
    }

    #[cfg(target_os = "macos")]
    {
        items.extend([
            workspace_command_opener(
                "terminal",
                "Terminal",
                "open",
                &["-a", "Terminal", "{workspace}"],
                "terminal",
            ),
            workspace_command_opener("vscode", "VS Code", "code", &["{workspace}"], "code"),
            workspace_command_opener("zed", "Zed", "zed", &["{workspace}"], "code"),
        ]);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        items.extend([
            workspace_command_opener(
                "terminal",
                "Terminal",
                "x-terminal-emulator",
                &["--working-directory", "{workspace}"],
                "terminal",
            ),
            workspace_command_opener("vscode", "VS Code", "code", &["{workspace}"], "code"),
            workspace_command_opener("zed", "Zed", "zed", &["{workspace}"], "code"),
        ]);
    }

    WorkspaceOpenersSettings {
        default_id: "file-manager".to_string(),
        items,
    }
}

pub(super) fn workspace_command_opener(
    id: &str,
    label: &str,
    command: &str,
    args: &[&str],
    icon: &str,
) -> WorkspaceOpenerSettings {
    WorkspaceOpenerSettings {
        id: id.to_string(),
        label: label.to_string(),
        kind: "command".to_string(),
        command: command.to_string(),
        args: args.iter().map(|arg| (*arg).to_string()).collect(),
        icon: icon.to_string(),
        enabled: true,
    }
}

pub fn effective_workspace_openers(settings: &SidecarDesktopSettings) -> WorkspaceOpenersSettings {
    settings
        .workspace_openers
        .clone()
        .and_then(|openers| normalize_workspace_openers(openers).ok())
        .unwrap_or_default()
}

pub(super) fn normalize_workspace_openers(
    mut openers: WorkspaceOpenersSettings,
) -> anyhow::Result<WorkspaceOpenersSettings> {
    openers.default_id = openers.default_id.trim().to_string();
    if openers.items.is_empty() {
        bail!("At least one workspace opener is required");
    }

    let mut ids = HashSet::new();
    for opener in &mut openers.items {
        opener.id = opener.id.trim().to_string();
        opener.label = opener.label.trim().to_string();
        opener.kind = opener.kind.trim().to_string();
        opener.command = opener.command.trim().to_string();
        opener.icon = opener.icon.trim().to_string();
        while opener
            .args
            .last()
            .is_some_and(|argument| argument.is_empty())
        {
            opener.args.pop();
        }
        if opener.id.is_empty() {
            bail!("Workspace opener ID is required");
        }
        if !ids.insert(opener.id.clone()) {
            bail!("Workspace opener IDs must be unique: {}", opener.id);
        }
        if opener.label.is_empty() {
            bail!("Workspace opener label is required: {}", opener.id);
        }
        match opener.kind.as_str() {
            "fileManager" => {}
            "command" if !opener.command.is_empty() => {}
            "command" => bail!("Workspace opener command is required: {}", opener.label),
            _ => bail!(
                "Unsupported workspace opener kind for {}: {}",
                opener.label,
                opener.kind
            ),
        }
        if !valid_workspace_opener_icon(&opener.icon) {
            opener.icon = "app".to_string();
        }
    }

    let Some(first_enabled) = openers.items.iter().find(|item| item.enabled) else {
        bail!("At least one workspace opener must be enabled");
    };
    if !openers
        .items
        .iter()
        .any(|item| item.enabled && item.id == openers.default_id)
    {
        openers.default_id = first_enabled.id.clone();
    }
    Ok(openers)
}

pub(super) fn valid_workspace_opener_icon(value: &str) -> bool {
    if matches!(value, "folder" | "terminal" | "code" | "linux" | "app") {
        return true;
    }
    value
        .strip_prefix("custom:")
        .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

pub fn data_home_from_settings(settings: &SidecarDesktopSettings) -> anyhow::Result<PathBuf> {
    if let Some(data_home) = settings
        .data_home
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        config_path_to_absolute(data_home)
    } else {
        Ok(default_data_home())
    }
}

/// Default data-home location: `<exe_dir>/data`. We avoid
/// the core semantics having to know about "exe directory" so the sidecar
/// owns this fallback.
pub(super) fn default_data_home() -> PathBuf {
    current_exe_dir()
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
        .join("data")
}

pub fn log_directory_from_settings(settings: &SidecarDesktopSettings, data_home: &Path) -> PathBuf {
    settings
        .log_dir
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| config_path_to_absolute(value).ok())
        .unwrap_or_else(|| data_home.join("logs"))
}

pub(super) fn effective_session_page_size(settings: &SidecarDesktopSettings) -> usize {
    match settings.session_page_size {
        Some(value @ (10 | 20 | 50)) => value,
        _ => DEFAULT_SESSION_PAGE_SIZE,
    }
}

pub async fn load_desktop_settings() -> anyhow::Result<SidecarDesktopSettings> {
    let path = desktop_settings_path()?;
    if tokio::fs::try_exists(&path).await? {
        let text = tokio::fs::read_to_string(path).await?;
        return Ok(serde_json::from_str(&text)?);
    }
    Ok(SidecarDesktopSettings::default())
}

pub(super) async fn write_desktop_settings(
    settings: &SidecarDesktopSettings,
) -> anyhow::Result<()> {
    let path = desktop_settings_path()?;
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let text = serde_json::to_string_pretty(settings)?;
    tokio::fs::write(path, text).await?;
    Ok(())
}

pub(super) fn desktop_settings_path() -> anyhow::Result<PathBuf> {
    Ok(current_exe_dir()?.join("desktop-settings.json"))
}

pub(super) fn display_path(path: impl AsRef<Path>) -> String {
    path.as_ref().to_string_lossy().replace('\\', "/")
}

pub(super) fn optional_string(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

pub(super) fn optional_trimmed_string(value: &str) -> Option<String> {
    optional_string(value)
}

pub(super) fn merge_sidecar_window_state(
    target: &mut SidecarWindowSettings,
    next: SidecarWindowSettings,
) {
    if next.mode.is_some() {
        target.mode = next.mode;
    }
    if next.main.is_some() {
        target.main = next.main;
    }
    if next.main_maximized.is_some() {
        target.main_maximized = next.main_maximized;
    }
    if next.bubble_position.is_some() {
        target.bubble_position = next.bubble_position;
    }
}

pub(super) fn parse_text_list(value: &str) -> Vec<String> {
    value
        .lines()
        .flat_map(|line| line.split(','))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect()
}

pub(super) fn normalize_tags(tags: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    tags.into_iter()
        .map(|tag| tag.trim().to_string())
        .filter(|tag| !tag.is_empty() && seen.insert(tag.to_lowercase()))
        .collect()
}

pub(super) fn parse_optional_u64(value: &str, label: &str) -> anyhow::Result<Option<u64>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    value
        .parse::<u64>()
        .map(Some)
        .map_err(|_| anyhow::anyhow!("{label} must be a positive integer"))
}

pub(super) fn optional_config_path(value: &str) -> anyhow::Result<Option<String>> {
    let Some(value) = optional_string(value) else {
        return Ok(None);
    };
    Ok(Some(path_to_config_string(config_path_to_absolute(
        &value,
    )?)))
}

pub(super) fn path_to_config_string(path: impl AsRef<Path>) -> String {
    path_to_config_string_inner(path.as_ref()).unwrap_or_else(|_| display_path(path))
}

pub(super) fn path_to_config_string_inner(path: &Path) -> anyhow::Result<String> {
    let exe_dir = current_exe_dir()?;
    Ok(path_to_config_string_with_exe_dir(&exe_dir, path))
}

pub(super) fn path_to_config_string_with_exe_dir(exe_dir: &Path, path: &Path) -> String {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        exe_dir.join(path)
    };
    let path = lexical_normalize(&path);
    if let Some(relative) = path_under_base(&exe_dir, &path) {
        if relative.as_os_str().is_empty() {
            return EXE_DIR_VAR.to_string();
        }
        return format!("{EXE_DIR_VAR}/{}", display_path(relative));
    }
    display_path(path)
}

pub(super) fn expand_exe_dir_path(value: &str) -> anyhow::Result<Option<PathBuf>> {
    let Some(rest) = value.strip_prefix(EXE_DIR_VAR) else {
        return Ok(None);
    };
    let exe_dir = current_exe_dir()?;
    let rest = rest.trim_start_matches(['/', '\\']);
    if rest.is_empty() {
        Ok(Some(exe_dir))
    } else {
        Ok(Some(exe_dir.join(rest)))
    }
}

pub(super) fn path_under_base(base: &Path, target: &Path) -> Option<PathBuf> {
    target.strip_prefix(base).ok().map(Path::to_path_buf)
}

pub(super) fn lexical_normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(component.as_os_str());
                }
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
        }
    }
    normalized
}
