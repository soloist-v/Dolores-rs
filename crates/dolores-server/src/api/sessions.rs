use super::*;

pub async fn list_sessions(
    state: &Application,
    request: ListSessionsRequest,
) -> Result<SidecarSessionPage, String> {
    let offset = request.offset.unwrap_or(0);
    let limit = request.limit.unwrap_or(20).clamp(1, 50);
    let query = request
        .query
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let service = core_service(state).await.map_err(format_command_error)?;
    let summaries = service
        .get_sessions(QuerySessionReq {
            kind: Some(AgentKind::Main),
            project_id: request
                .project_id
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            query,
            limit: Some(limit + 1),
            offset: Some(offset),
            ..QuerySessionReq::default()
        })
        .await
        .context("failed to list sessions")
        .map_err(format_command_error)?;
    let has_more = summaries.len() > limit;
    let mut rows: Vec<SidecarSession> = summaries
        .into_iter()
        .take(limit)
        .map(SidecarSession::from)
        .collect();
    // Compute a preview for each session by reading its most-recent
    // user/assistant message. Paging keeps this enrichment bounded.
    for row in rows.iter_mut() {
        if let Ok(items) = preview_messages(&service, &row.id, 32).await {
            row.preview = items
                .into_iter()
                .find(|item| !item.content.trim().is_empty())
                .map(|item| item.content)
                .unwrap_or_default();
        }
    }
    Ok(SidecarSessionPage {
        items: rows,
        offset,
        has_more,
    })
}

pub async fn list_projects(state: &Application) -> Result<Vec<SidecarProject>, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let projects = service
        .get_projects()
        .await
        .context("failed to list projects")
        .map_err(format_command_error)?;
    let mut rows = Vec::with_capacity(projects.len());
    for project in projects {
        let latest_session_updated_at = service
            .get_sessions(QuerySessionReq {
                kind: Some(AgentKind::Main),
                project_id: Some(project.id.clone()),
                limit: Some(1),
                ..QuerySessionReq::default()
            })
            .await
            .context("failed to load project activity")
            .map_err(format_command_error)?
            .into_iter()
            .next()
            .map(|summary| summary.session.updated_at.to_rfc3339());
        let mut row = SidecarProject::from(project);
        row.latest_session_updated_at = latest_session_updated_at;
        rows.push(row);
    }
    Ok(rows)
}

pub async fn create_project(
    state: &Application,
    request: CreateProjectRequest,
) -> Result<SidecarProject, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .create_project(request.name, PathBuf::from(request.root_path))
        .await
        .context("failed to create project")
        .map(SidecarProject::from)
        .map_err(format_command_error)
}

pub async fn load_session_summary(
    state: &Application,
    session_id: String,
) -> Result<SidecarSession, String> {
    let session_id = session_id.trim();
    if session_id.is_empty() {
        return Err("Session id is required".to_string());
    }
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .get_session(session_id)
        .await
        .map(SidecarSession::from)
        .with_context(|| format!("failed to load session {session_id}"))
        .map_err(format_command_error)
}

pub async fn list_child_sessions(
    state: &Application,
    request: ListChildSessionsRequest,
) -> Result<SidecarChildSessionPage, String> {
    let parent_id = request.parent_id.trim();
    if parent_id.is_empty() {
        return Err("Parent session id is required".to_string());
    }
    let offset = request.offset.unwrap_or(0);
    let limit = request.limit.unwrap_or(20).clamp(1, 50);
    let service = core_service(state).await.map_err(format_command_error)?;
    let rows = service
        .get_sessions(QuerySessionReq {
            parent_id: Some(parent_id.to_string()),
            limit: Some(limit + 1),
            offset: Some(offset),
            ..QuerySessionReq::default()
        })
        .await
        .with_context(|| format!("failed to list child sessions for {parent_id}"))
        .map_err(format_command_error)?;
    let has_more = rows.len() > limit;
    let mut items = Vec::with_capacity(rows.len().min(limit));
    for summary in rows.into_iter().take(limit) {
        let agent_kind = summary.session.agent_kind.as_ref().to_string();
        let current_model_id = summary.session.current_model_id.clone().unwrap_or_default();
        let row = SidecarSession::from(summary);
        let preview = preview_messages(&service, &row.id, 32)
            .await
            .ok()
            .and_then(|messages| {
                messages
                    .into_iter()
                    .find(|item| !item.content.trim().is_empty())
                    .map(|item| item.content)
            })
            .unwrap_or_default();
        items.push(SidecarChildSession {
            id: row.id,
            title: row.title,
            workspace: row.workspace,
            updated_at: row.updated_at,
            status: row.status,
            agent_live_status: row.agent_live_status,
            preview,
            agent_kind,
            current_model_id,
        });
    }
    Ok(SidecarChildSessionPage {
        items,
        offset,
        has_more,
    })
}

pub async fn list_session_references(
    state: &Application,
    request: ListSessionReferencesRequest,
) -> Result<SidecarSessionReferencePage, String> {
    let limit = request.limit.unwrap_or(20).clamp(1, 50);
    let offset = request.offset.unwrap_or(0);
    let service = core_service(state).await.map_err(format_command_error)?;
    let rows = service
        .get_sessions(QuerySessionReq {
            kind: Some(AgentKind::Main),
            status: None,
            parent_id: None,
            project_id: None,
            query: request.query,
            exclude_ids: request.exclude_session_ids,
            limit: Some(limit + 1),
            offset: Some(offset),
        })
        .await
        .context("failed to list session references")
        .map_err(format_command_error)?;
    let has_more = rows.len() > limit;
    let items = rows
        .into_iter()
        .take(limit)
        .map(|summary| {
            let row = SidecarSession::from(summary);
            SidecarSessionReference {
                id: row.id,
                project_id: row.project_id,
                title: row.title,
                workspace: row.workspace,
                updated_at: row.updated_at,
            }
        })
        .collect();
    Ok(SidecarSessionReferencePage {
        items,
        offset,
        has_more,
    })
}

pub async fn list_reference_directory(
    request: ListReferenceDirectoryRequest,
) -> Result<SidecarReferenceDirectoryPage, String> {
    let limit = request.limit.unwrap_or(100).clamp(1, 250);
    let offset = request.offset.unwrap_or(0);
    let requested = request
        .path
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if requested.is_none() {
        return list_reference_roots(offset, limit)
            .await
            .map_err(format_command_error);
    }

    let path = PathBuf::from(requested.unwrap());
    if !path.is_absolute() {
        return Err(format!(
            "Directory path must be absolute: {}",
            path.display()
        ));
    }
    let metadata = tokio::fs::metadata(&path)
        .await
        .with_context(|| format!("failed to inspect directory {}", path.display()))
        .map_err(format_command_error)?;
    if !metadata.is_dir() {
        return Err(format!("Path is not a directory: {}", path.display()));
    }

    let mut read_dir = tokio::fs::read_dir(&path)
        .await
        .with_context(|| format!("failed to read directory {}", path.display()))
        .map_err(format_command_error)?;
    let mut entries = Vec::new();
    while let Some(entry) = read_dir
        .next_entry()
        .await
        .map_err(|error| format_command_error(error.into()))?
    {
        let entry_path = entry.path();
        let Ok(metadata) = entry.metadata().await else {
            continue;
        };
        let is_directory = metadata.is_dir();
        let modified_at = metadata.modified().ok().map(|modified| {
            DateTime::<Utc>::from(modified).to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        });
        entries.push(SidecarReferenceDirectoryEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: display_path(&entry_path),
            kind: if is_directory { "directory" } else { "file" }.to_string(),
            size: (!is_directory).then_some(metadata.len()),
            modified_at,
        });
    }
    entries.sort_by(|left, right| {
        let left_directory = left.kind == "directory";
        let right_directory = right.kind == "directory";
        right_directory
            .cmp(&left_directory)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    let has_more = entries.len() > offset.saturating_add(limit);
    let entries = entries.into_iter().skip(offset).take(limit).collect();
    Ok(SidecarReferenceDirectoryPage {
        current_path: display_path(&path),
        parent_path: path.parent().map(display_path),
        entries,
        offset,
        has_more,
    })
}

pub(super) async fn list_reference_roots(
    offset: usize,
    limit: usize,
) -> anyhow::Result<SidecarReferenceDirectoryPage> {
    let mut entries = Vec::new();
    #[cfg(target_os = "windows")]
    {
        for letter in b'A'..=b'Z' {
            let path = PathBuf::from(format!("{}:\\", letter as char));
            if tokio::fs::try_exists(&path).await.unwrap_or(false) {
                entries.push(SidecarReferenceDirectoryEntry {
                    name: format!("{}:", letter as char),
                    path: display_path(&path),
                    kind: "directory".to_string(),
                    size: None,
                    modified_at: None,
                });
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        entries.push(SidecarReferenceDirectoryEntry {
            name: "/".to_string(),
            path: "/".to_string(),
            kind: "directory".to_string(),
            size: None,
            modified_at: None,
        });
    }
    let has_more = entries.len() > offset.saturating_add(limit);
    let entries = entries.into_iter().skip(offset).take(limit).collect();
    Ok(SidecarReferenceDirectoryPage {
        current_path: String::new(),
        parent_path: None,
        entries,
        offset,
        has_more,
    })
}

pub async fn load_session_timeline(
    state: &Application,
    session_id: String,
) -> Result<SidecarTimelinePage, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let items = service
        .query_latest_conversation(&session_id, 100)
        .await
        .with_context(|| format!("failed to load timeline for session {session_id}"))
        .map_err(format_command_error)?;
    let older_cursor = items.pagination.next_cursor.clone();
    let tool_results = items.tool_results;
    Ok(SidecarTimelinePage {
        run: items.run,
        snapshot: items.snapshot,
        items: project_conversation_rows(&items.items, &session_id, &tool_results),
        older_cursor,
    })
}

pub async fn load_session_timeline_before(
    state: &Application,
    session_id: String,
    before_cursor: String,
) -> Result<SidecarTimelinePage, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let items = service
        .query_conversation_before(&session_id, &before_cursor, 100)
        .await
        .with_context(|| {
            format!(
                "failed to load timeline before cursor {before_cursor} for session {session_id}"
            )
        })
        .map_err(format_command_error)?;
    let older_cursor = items.pagination.next_cursor.clone();
    let tool_results = items.tool_results;
    Ok(SidecarTimelinePage {
        run: items.run,
        snapshot: items.snapshot,
        items: project_conversation_rows(&items.items, &session_id, &tool_results),
        older_cursor,
    })
}

pub async fn load_session_timeline_entries(
    state: &Application,
    request: LoadTimelineEntriesRequest,
) -> Result<Vec<SidecarTimelineEntry>, String> {
    const MAX_ENTRY_IDS: usize = 256;

    let session_id = request.session_id.trim();
    if session_id.is_empty() {
        return Err("Session id is required".to_string());
    }
    let mut conversation_ids = request
        .conversation_ids
        .into_iter()
        .filter(|id| *id > 0)
        .collect::<Vec<_>>();
    conversation_ids.sort_unstable();
    conversation_ids.dedup();
    if conversation_ids.len() > MAX_ENTRY_IDS {
        return Err(format!(
            "At most {MAX_ENTRY_IDS} conversation entries can be loaded at once"
        ));
    }

    let service = core_service(state).await.map_err(format_command_error)?;
    let page = service
        .query_conversation_entries(session_id, &conversation_ids)
        .await
        .map_err(format_command_error)?;
    let tool_results = page.tool_results;
    let rows = page.items;
    Ok(rows
        .into_iter()
        .map(|row| {
            let conversation_id = row.id;
            let mut items = split_conversation_to_chat_items(&row, &tool_results);
            for item in &mut items {
                item.session_id = session_id.to_string();
            }
            SidecarTimelineEntry {
                run: page.run.clone(),
                snapshot: page.snapshot.clone(),
                conversation_id,
                items,
            }
        })
        .collect())
}

pub async fn load_session_stream_preview(
    state: &Application,
    session_id: String,
    cursor: Option<String>,
) -> Result<SidecarStreamPreview, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let session_id = session_id.trim().to_string();
    if session_id.is_empty() {
        return Err("Session id is required".to_string());
    }

    let preview = service
        .conversation_preview(&session_id, cursor.as_deref())
        .await
        .map_err(format_command_error)?;
    let chunks = preview.parts;
    let parts = chunks
        .into_iter()
        .map(|chunk| match chunk {
            dolores_infra::storage::conversation::preview::StreamContent::Text(text) => {
                SidecarStreamPart::Text(text.text)
            }
            dolores_infra::storage::conversation::preview::StreamContent::ReasoningDelta {
                reasoning,
                ..
            } => SidecarStreamPart::Reasoning(reasoning),
        })
        .collect();

    Ok(SidecarStreamPreview {
        source: preview.source,
        session_id,
        parts,
        cursor: preview.cursor,
        reset: preview.reset,
    })
}

pub async fn agent_conversation(
    state: &Application,
    session_id: &str,
    cursor: Option<&str>,
    known: Option<dolores_infra::storage::conversation::reader::ConversationSnapshot>,
) -> Result<SidecarConversationView, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let view = service
        .agent_conversation(session_id, cursor, known)
        .await
        .map_err(format_command_error)?;
    let timeline = view.timeline.map(|page| SidecarTimelinePage {
        run: page.run,
        snapshot: page.snapshot,
        items: project_conversation_rows(&page.items, session_id, &page.tool_results),
        older_cursor: page.pagination.next_cursor,
    });
    let preview = SidecarStreamPreview {
        source: view.preview.source,
        session_id: session_id.into(),
        cursor: view.preview.cursor,
        reset: view.preview.reset,
        parts: view
            .preview
            .parts
            .into_iter()
            .map(|part| match part {
                dolores_infra::storage::conversation::preview::StreamContent::Text(text) => {
                    SidecarStreamPart::Text(text.text)
                }
                dolores_infra::storage::conversation::preview::StreamContent::ReasoningDelta {
                    reasoning,
                    ..
                } => SidecarStreamPart::Reasoning(reasoning),
            })
            .collect(),
    };
    Ok(SidecarConversationView {
        snapshot: view.snapshot,
        timeline,
        preview,
    })
}

pub async fn load_subagent_timeline(
    state: &Application,
    request: LoadSubagentTimelineRequest,
) -> Result<SidecarChatPage, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let child_id = request.child_id.trim();
    if child_id.is_empty() {
        return Err("Child agent id is required".to_string());
    }
    // Subagent sessions are themselves `SessionData` rows; the
    // "timeline" is the conversation rows in their own SQLite file.
    // The renderer's request still carries a `session_db_path` for
    // backwards-compatibility — we ignore it and use the canonical
    // conversation store from `CoreService::query_conversation`.
    let _ = request.session_db_path;
    let page = request.page.unwrap_or(1).max(1);
    let page_size = request.page_size.unwrap_or(50).clamp(1, 100);
    // The core API is cursor-based. Walk one bounded page at a time so
    // arbitrary page numbers keep working beyond QueryConversationReq's
    // per-request limit instead of repeatedly returning the first 1000 rows.
    let mut cursor = None;
    let mut slice = Vec::new();
    let mut tool_results = ToolResultMap::new();
    let mut has_more = false;
    let mut loaded_count = 0_i64;
    for current_page in 1..=page {
        let resp = service
            .query_conversation(QueryConversationReq {
                session_id: child_id.to_string(),
                cursor,
                limit: Some(page_size as usize),
            })
            .await
            .with_context(|| {
                format!("failed to load subagent timeline page {current_page} for {child_id}")
            })
            .map_err(format_command_error)?;
        loaded_count += resp.items.len() as i64;
        has_more = resp.pagination.has_more;
        if current_page == page {
            tool_results = resp.tool_results;
            slice = resp.items;
            break;
        }
        let Some(next_cursor) = resp.pagination.next_cursor else {
            has_more = false;
            break;
        };
        cursor = Some(next_cursor);
    }
    let total = loaded_count + i64::from(has_more);
    Ok(SidecarChatPage {
        items: project_conversation_rows(&slice, child_id, &tool_results),
        total,
        page,
        page_size,
        has_more,
    })
}

pub async fn send_user_input(
    state: &Application,
    request: SendUserInputRequest,
) -> Result<SendUserInputResponse, String> {
    use crate::application::input_document::InputTarget;
    let command_key = request.command_key.clone();
    if command_key.is_empty() || command_key.len() > 128 {
        return Err("invalid command key".into());
    }
    let service = core_service(state).await.map_err(format_command_error)?;
    let _admission = service.document_admission(&command_key).await;
    let summary = if let Some(id) = service
        .document_retry_session(&request)
        .await
        .map_err(format_command_error)?
    {
        service
            .get_session(&id)
            .await
            .map_err(format_command_error)?
    } else {
        let (input, source) = service
            .prepare_document(&request)
            .await
            .map_err(format_command_error)?;
        match request.target.clone() {
            InputTarget::Existing { session_id, run_id } => {
                service
                    .send_input(SendInputReq {
                        input_source: Some(source),
                        command_key: Some(command_key.clone()),
                        run_id,
                        session_id: session_id.clone(),
                        user_input: input,
                    })
                    .await
                    .map_err(format_command_error)?;
                service
                    .get_session(&session_id)
                    .await
                    .map_err(format_command_error)?
            }
            InputTarget::New { binding, execution } => {
                let workspace_dir =
                    validate_new_session_workspace(None, binding.workspace_dir.as_deref())
                        .await
                        .map_err(format_command_error)?;
                let session_context = Some(CreateSessionContext {
                    project: binding.project.map(|p| match p {
                        SidecarProjectContext::Existing { project_id } => {
                            CoreProjectContext::Existing { project_id }
                        }
                        SidecarProjectContext::Draft { name, root_path } => {
                            CoreProjectContext::Draft {
                                name,
                                root_path: PathBuf::from(root_path),
                            }
                        }
                    }),
                });
                service
                    .create_session_bound(
                        CreateSessionReq {
                            input_source: Some(source),
                            user_input: Some(input),
                            workspace_dir,
                            session_context,
                        },
                        Some(dolores_infra::session::SessionCreationCommand {
                            execution: Some(execution),
                            key: command_key.clone(),
                            fingerprint: crate::application::CoreService::document_request_digest(
                                &request,
                            )
                            .map_err(format_command_error)?,
                        }),
                    )
                    .await
                    .map_err(format_command_error)?
            }
        }
    };
    let session_id = summary.session.id.clone();

    let all_sessions = service
        .get_sessions(QuerySessionReq::agent_kind(AgentKind::Main))
        .await
        .map_err(format_command_error)?;
    let timeline_resp = service
        .query_latest_conversation(&session_id, 100)
        .await
        .map_err(format_command_error)?;
    let tool_results = timeline_resp.tool_results;
    let timeline = project_conversation_rows(&timeline_resp.items, &session_id, &tool_results);
    let sidecar_session: SidecarSession = summary.into();
    let sidecar_sessions: Vec<SidecarSession> =
        all_sessions.into_iter().map(SidecarSession::from).collect();

    let receipt = service
        .input_receipt(&session_id, &command_key)
        .await
        .map_err(format_command_error)?;
    let run = service.run_snapshot(&session_id);
    Ok(SendUserInputResponse {
        input_receipt: receipt,
        run,
        session: sidecar_session,
        sessions: sidecar_sessions,
        timeline,
        timeline_older_cursor: timeline_resp.pagination.next_cursor,
        status: "Running".to_string(),
        final_answer: None,
    })
}

pub async fn open_session(
    state: &Application,
    request: OpenSessionRequest,
) -> Result<SendUserInputResponse, String> {
    let session_id = request.session_id.trim().to_string();
    if session_id.is_empty() {
        return Err("Session id is required".to_string());
    }

    let user_input = Vec::new();

    let service = core_service(state).await.map_err(format_command_error)?;
    let _summary = service
        .send_input(SendInputReq {
            input_source: None,
            command_key: None,
            run_id: None,
            session_id: session_id.clone(),
            user_input,
        })
        .await
        .map_err(|error| format_command_error(error.context("failed to open session")))?;
    let summary: CoreSessionSummary = service
        .get_session(session_id.as_str())
        .await
        .map_err(|error| format_command_error(error.context("failed to load session")))?;

    let all_sessions = service
        .get_sessions(QuerySessionReq::agent_kind(AgentKind::Main))
        .await
        .map_err(format_command_error)?;
    let timeline_resp = service
        .query_latest_conversation(&session_id, 100)
        .await
        .map_err(format_command_error)?;
    let tool_results = timeline_resp.tool_results;
    let timeline = project_conversation_rows(&timeline_resp.items, &session_id, &tool_results);
    let sidecar_session: SidecarSession = summary.into();
    let sidecar_sessions: Vec<SidecarSession> =
        all_sessions.into_iter().map(SidecarSession::from).collect();

    Ok(SendUserInputResponse {
        input_receipt: None,
        run: service.run_snapshot(&session_id),
        session: sidecar_session,
        sessions: sidecar_sessions,
        timeline,
        timeline_older_cursor: timeline_resp.pagination.next_cursor,
        status: "Ready".to_string(),
        final_answer: None,
    })
}

pub async fn interrupt_session(
    state: &Application,
    request: InterruptRunRequest,
) -> Result<dolores_core::agent::StopReceipt, String> {
    let session_id = request.session_id.trim();
    if session_id.is_empty() {
        return Err("Session id is required".to_string());
    }
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .interrupt_run(session_id, &request.run_id)
        .map_err(format_command_error)
}

/// Stop and unload the session agent. The next input reopens the session with
/// the latest model, MCP, and installed-tool configuration.
pub async fn stop_session(
    state: &Application,
    request: SessionActionRequest,
) -> Result<(), String> {
    let session_id = request.session_id.trim();
    if session_id.is_empty() {
        return Err("Session id is required".to_string());
    }
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .stop_session(session_id)
        .await
        .map_err(|error| format_command_error(error.context("failed to stop session")))?;
    Ok(())
}

/// Resume a session without adding another user message. `send_input` is the
/// single CoreService entry point: it reuses a live agent or reopens a stopped
/// one, then treats the empty input as continuation.
pub async fn resume_session(
    state: &Application,
    request: SessionActionRequest,
) -> Result<(), String> {
    let session_id = request.session_id.trim();
    if session_id.is_empty() {
        return Err("Session id is required".to_string());
    }
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .send_input(SendInputReq {
            input_source: None,
            command_key: None,
            run_id: None,
            session_id: session_id.to_string(),
            user_input: Vec::new(),
        })
        .await
        .map_err(|error| format_command_error(error.context("failed to resume session")))?;
    Ok(())
}

/// Mask the conversation row identified by `start_id` and every existing row
/// after it, returning the surviving timeline projected into the same
/// `SidecarChatItem` shape the timeline renderer already consumes. The
/// frontend uses the returned list to (a) refresh the on-screen
/// conversation without a second `load_session_timeline` round-trip
/// and (b) re-populate the composer with the text of the reset prompt.
pub async fn truncate_conversation(
    state: &Application,
    request: TruncateConversationRequest,
) -> Result<SidecarChatPage, String> {
    let session_id = request.session_id.trim();
    if session_id.is_empty() {
        return Err("Session id is required".to_string());
    }
    let service = core_service(state).await.map_err(format_command_error)?;
    let survivors = service
        .truncate_session(
            session_id,
            request.start_id,
            request.expected_history_revision,
            request.command_key,
        )
        .await
        .map_err(|error| format_command_error(error.context("failed to truncate conversation")))?;
    let tool_results = load_tool_results_for_rows(&service, session_id, &survivors)
        .await
        .map_err(format_command_error)?;
    let items = project_conversation_rows(&survivors, session_id, &tool_results);
    let total = items.len() as i64;
    Ok(SidecarChatPage {
        items,
        total,
        page: 1,
        page_size: total as i64,
        has_more: false,
    })
}

pub async fn load_tool_call(
    state: &Application,
    session_id: String,
    tool_call_db_id: i64,
    tool_call_id: Option<String>,
    tool_part_index: Option<usize>,
) -> Result<Option<SidecarToolCall>, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let mut rows = service
        .query_conversation_by_ids(&session_id, &[tool_call_db_id])
        .await
        .map_err(format_command_error)?;
    let Some(item) = rows.pop() else {
        return Ok(None);
    };
    let matches = match &item.message {
        Message::Assistant(assistant) => assistant
            .content
            .iter()
            .enumerate()
            .filter_map(|(index, part)| match part {
                AssistantContent::ToolCall(call)
                    if tool_part_index.is_none_or(|p| p == index)
                        && tool_call_id
                            .as_ref()
                            .is_none_or(|id| id == &call.id.to_string()) =>
                {
                    Some((index, call))
                }
                _ => None,
            })
            .collect::<Vec<_>>(),
        _ => vec![],
    };
    if matches.len() > 1 {
        return Err("tool content position is required for an ambiguous call".into());
    }
    let Some((index, call)) = matches.first().copied() else {
        return Ok(None);
    };
    let result_row = service
        .get_tool_call_result_at(&session_id, tool_call_db_id, index)
        .await
        .map_err(format_command_error)?;
    let mut result = build_sidecar_tool_call(
        &item,
        tool_call_db_id,
        call,
        result_row
            .as_ref()
            .and_then(|row| tool_result_message_text(&row.message)),
    )
    .unwrap();
    if let Some(row) = &result_row {
        result.metadata["files"] = json!(conversation_images(&row.message, &session_id, None));
    }
    result.session_id = session_id.clone();
    result.run_id = item.run_id.clone();
    result.status = tool_call_status(result_row.as_ref()).into();
    result.finished_at = result_row.as_ref().map(|row| row.ts.to_rfc3339());
    result.actual_executions = service
        .call_executions(&session_id, tool_call_db_id, index)
        .await
        .map_err(format_command_error)?;
    for execution in &mut result.actual_executions {
        if let Ok(dolores_infra::tools::ToolOutput::Content(parts)) = &mut execution.outcome {
            for part in parts {
                if let rig_core::message::ToolResultContent::Image(image) = part {
                    if let rig_core::message::DocumentSourceKind::Url(url) = &image.data {
                        if let Some(url) = scoped_file_url(url, &session_id) {
                            image.data = rig_core::message::DocumentSourceKind::Url(url);
                        }
                    }
                }
            }
        }
    }
    Ok(Some(result))
}

pub async fn list_pending_agent_input(
    state: &Application,
    request: SessionActionRequest,
) -> Result<Vec<AgentInputRequestData>, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .list_pending_agent_input(request.session_id.trim())
        .await
        .map_err(format_command_error)
}

pub async fn answer_agent_input(
    state: &Application,
    request: AnswerAgentInputRequest,
) -> Result<(), String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .answer_agent_input(
            request.session_id.trim(),
            request.request_id.trim(),
            request.answer,
        )
        .await
        .map_err(format_command_error)
}

pub async fn cancel_agent_input(
    state: &Application,
    request: AgentInputActionRequest,
) -> Result<(), String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .cancel_agent_input(request.session_id.trim(), request.request_id.trim())
        .await
        .map_err(format_command_error)
}

pub async fn get_agent_plan(
    state: &Application,
    request: SessionActionRequest,
) -> Result<Option<AgentPlanData>, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .get_agent_plan(request.session_id.trim())
        .await
        .map_err(format_command_error)
}

pub async fn get_session_resource_settings(
    state: &Application,
    request: SessionActionRequest,
) -> Result<SidecarSessionResourceSettings, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    load_session_resource_settings(&service, request.session_id.trim())
        .await
        .map_err(format_command_error)
}

pub async fn get_session_model_settings(
    state: &Application,
    request: SessionActionRequest,
) -> Result<SidecarSessionModelSettings, String> {
    let session_id = request.session_id.trim();
    if session_id.is_empty() {
        return Err("Select a session first".to_string());
    }
    let service = core_service(state).await.map_err(format_command_error)?;
    let config = service
        .agent_configuration(session_id)
        .await
        .map_err(format_command_error)?;
    Ok(SidecarSessionModelSettings {
        revision: config.revision,
        model_id: Some(config.execution.model_id),
        model_additional_params: config.execution.model_parameters,
    })
}

pub async fn save_session_model_settings(
    state: &Application,
    request: SaveSessionModelSettingsRequest,
) -> Result<SidecarSessionModelSettings, String> {
    let session_id = request.session_id.trim();
    let model_id = request.model_id.trim();
    if session_id.is_empty() {
        return Err("Select a session first".to_string());
    }
    if model_id.is_empty() {
        return Err("Model is required".to_string());
    }
    if !request.model_additional_params.is_object() {
        return Err("Model additional parameters must be a JSON object".to_string());
    }
    let service = core_service(state).await.map_err(format_command_error)?;
    let session = service
        .update_session_model_settings(
            session_id,
            model_id,
            request.model_additional_params,
            request.expected_revision,
        )
        .await
        .map_err(format_command_error)?;
    Ok(SidecarSessionModelSettings {
        revision: service
            .agent_configuration(session_id)
            .await
            .map_err(format_command_error)?
            .revision,
        model_id: session.current_model_id,
        model_additional_params: session.extra_data.model_additional_params,
    })
}

pub async fn save_session_resource_rule(
    state: &Application,
    request: SaveSessionResourceRuleRequest,
) -> Result<SidecarSessionResourceSettings, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let session_id = request.session_id.trim();
    let kind = parse_session_resource_kind(&request.resource_kind)?;
    let effect = parse_session_rule_effect(&request.effect)?;
    service
        .upsert_session_resource_rule(session_id, kind, &request.target_id, effect)
        .await
        .map_err(format_command_error)?;
    load_session_resource_settings(&service, session_id)
        .await
        .map_err(format_command_error)
}

pub async fn delete_session_resource_rule(
    state: &Application,
    request: DeleteSessionResourceRuleRequest,
) -> Result<SidecarSessionResourceSettings, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let session_id = request.session_id.trim();
    let kind = parse_session_resource_kind(&request.resource_kind)?;
    service
        .delete_session_resource_rule(session_id, kind, &request.target_id)
        .await
        .map_err(format_command_error)?;
    load_session_resource_settings(&service, session_id)
        .await
        .map_err(format_command_error)
}

pub(super) async fn load_session_resource_settings(
    service: &CoreService,
    session_id: &str,
) -> anyhow::Result<SidecarSessionResourceSettings> {
    if session_id.is_empty() {
        bail!("Select a session first");
    }
    let session = service.get_session(session_id).await?.session;
    let mcp_rule_rows = service
        .list_session_resource_rules(session_id, SessionResourceKind::McpServer)
        .await?
        .into_iter()
        .map(|rule| SidecarSessionResourceRule {
            target_id: rule.target_id,
            effect: session_rule_effect_name(rule.effect),
        })
        .collect();
    let mcp_servers = service
        .list_mcp_servers()
        .await?
        .into_iter()
        .map(|server| {
            let globally_available = server.registration.enabled
                && server
                    .registration
                    .allowed_agent_kinds
                    .contains(&session.agent_kind);
            let details = match &server.manifest.server {
                McpServerSpec::Stdio(config) => config.program.clone(),
                McpServerSpec::StreamableHttp(config) | McpServerSpec::Sse(config) => {
                    config.url.clone()
                }
                McpServerSpec::Command(config) => config.program.clone(),
            };
            SidecarSessionResourceItem {
                globally_available,
                id: server.registration.id,
                name: server.manifest.name,
                details,
            }
        })
        .collect();
    Ok(SidecarSessionResourceSettings {
        mcp_rules: mcp_rule_rows,
        mcp_servers,
    })
}

pub(super) fn parse_session_rule_effect(value: &str) -> Result<SessionRuleEffect, String> {
    match value.trim() {
        "include" => Ok(SessionRuleEffect::Include),
        "exclude" => Ok(SessionRuleEffect::Exclude),
        other => Err(format!("Unsupported session rule effect: {other}")),
    }
}

pub(super) fn session_rule_effect_name(effect: SessionRuleEffect) -> String {
    match effect {
        SessionRuleEffect::Include => "include",
        SessionRuleEffect::Exclude => "exclude",
    }
    .to_string()
}

pub(super) fn parse_session_resource_kind(value: &str) -> Result<SessionResourceKind, String> {
    match value.trim() {
        "mcp_server" => Ok(SessionResourceKind::McpServer),
        other => Err(format!("Unsupported session resource kind: {other}")),
    }
}

pub async fn delete_session(
    state: &Application,
    request: DeleteSessionRequest,
) -> Result<SidecarDeleteSessionResult, String> {
    if request.session_id.trim().is_empty() {
        return Err("Select a session first".to_string());
    }
    let service = core_service(state).await.map_err(format_command_error)?;
    let _ = service
        .delete_session_with_options(&request.session_id, request.delete_workspace)
        .await
        .with_context(|| format!("failed to delete session {}", request.session_id))
        .map_err(format_command_error)?;
    Ok(SidecarDeleteSessionResult {
        deleted: true,
        cleanup_errors: Vec::new(),
    })
}

pub async fn rename_session(
    state: &Application,
    request: RenameSessionRequest,
) -> Result<(), String> {
    let session_id = request.session_id.trim();
    if session_id.is_empty() {
        return Err("Select a session first".to_string());
    }
    let name = request.name.trim();
    if name.is_empty() {
        return Err("Session title is required".to_string());
    }
    let service = core_service(state).await.map_err(format_command_error)?;
    service
        .update_session(UpdateSessionReq {
            session_id: session_id.to_string(),
            name: name.to_string(),
            current_model_id: None,
        })
        .await
        .with_context(|| format!("failed to rename session {session_id}"))
        .map_err(format_command_error)?;
    Ok(())
}

pub(super) async fn validate_new_session_workspace(
    session_id: Option<&str>,
    requested: Option<&str>,
) -> anyhow::Result<Option<PathBuf>> {
    let Some(requested) = requested.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if session_id.is_some() {
        bail!("workspaceDir can only be used when creating a new session");
    }
    let workspace = PathBuf::from(requested);
    let metadata = tokio::fs::metadata(&workspace)
        .await
        .with_context(|| format!("failed to inspect workspace {}", workspace.display()))?;
    if !metadata.is_dir() {
        bail!("Workspace is not a directory: {}", workspace.display());
    }
    Ok(Some(workspace))
}

/// Inspection is read-only: it never creates an agent or starts a resource.
pub async fn get_tool_runtime_state(
    state: &Application,
    session_id: &str,
) -> Result<Option<dolores_infra::tools::ScopeRuntimeSnapshot>, String> {
    Ok(state
        .current_core()
        .await
        .and_then(|service| service.get_tool_runtime_state(session_id)))
}

/// Query runtime state without starting an agent or a managed resource.
pub async fn get_agent_run(
    state: &Application,
    request: SessionActionRequest,
) -> Result<Option<dolores_core::agent::RunSnapshot>, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    Ok(service.run_snapshot(&request.session_id))
}

pub async fn resolve_input(
    state: &Application,
    session_id: Option<String>,
    command_key: String,
) -> Result<Option<serde_json::Value>, String> {
    if command_key.is_empty() {
        return Err("Command key is required".into());
    }
    core_service(state)
        .await
        .map_err(format_command_error)?
        .resolve_input(session_id.as_deref(), &command_key)
        .await
        .map_err(format_command_error)
}
