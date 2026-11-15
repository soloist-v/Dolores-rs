//! Host-side input preparation. Resources cannot configure or restart an agent.
#[cfg(test)]
mod tests;
mod uploads;
use super::CoreService;
use anyhow::{Result, ensure};
use dolores_core::agent::{InputSource, InputSourceFile};
use dolores_infra::{
    database::model::{ModelData, ProjectData, SessionData, Table},
    input::document::*,
    storage::conversation::{configuration, resources},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf};
pub use uploads::*;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocumentSubmission {
    pub command_key: String,
    pub draft_id: String,
    pub target: InputTarget,
    pub expected_configuration_revision: Option<i64>,
    pub document: UserDocument,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum InputTarget {
    New {
        binding: CreationBinding,
        execution: configuration::ExecutionSettings,
    },
    Existing {
        session_id: String,
        run_id: Option<String>,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreationBinding {
    pub project: Option<crate::api::SidecarProjectContext>,
    pub workspace_dir: Option<String>,
}
impl CoreService {
    pub async fn document_admission(&self, key: &str) -> tokio::sync::OwnedMutexGuard<()> {
        self.input_admission(format!("document:{key}")).await
    }

    pub async fn input_host(&self) -> Result<Value> {
        Ok(
            json!({"hostId":self.input_host_id().await?,"limits":{"bodyBytes":MAX_BODY_BYTES,"resources":MAX_RESOURCES,"occurrences":MAX_OCCURRENCES,"fileBytes":MAX_FILE_BYTES,"totalBytes":MAX_TOTAL_BYTES}}),
        )
    }
    pub async fn agent_configuration(&self, id: &str) -> Result<configuration::AgentConfiguration> {
        let session = SessionData::find_by_id(self.ctx.data_home().db_pool(), id).await?;
        let store = self.ctx.data_home().open_session(id).await?;
        if let Some(value) = configuration::get(store.read_pool()).await? {
            return Ok(value);
        }
        let selected = dolores_infra::model::get_model_default(
            self.ctx.data_home().db_pool(),
            session.current_model_id.clone(),
            &self.ctx.data_home().get_config(),
            session.agent_kind,
        )
        .await?;
        configuration::seal(store.conversation_pool(), &session, &selected.id).await
    }
    pub async fn conversation_boundary(&self, id: &str) -> Result<ConversationBoundary> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), id).await?;
        let store = self.ctx.data_home().open_session(id).await?;
        let (store_generation,through_commit_seq,through_message_seq,history_revision):(String,i64,i64,i64)=sqlx::query_as("SELECT store_generation,last_commit_seq,last_message_seq,history_revision FROM session_meta").fetch_one(store.read_pool()).await?;
        Ok(ConversationBoundary {
            store_generation,
            through_commit_seq,
            through_message_seq,
            history_revision,
        })
    }
    pub async fn prepare_document(
        &self,
        request: &DocumentSubmission,
    ) -> Result<(Vec<rig_core::message::UserContent>, InputSource)> {
        request.document.validate()?;
        if matches!(request.target, InputTarget::New { .. }) {
            let command = dolores_infra::session::SessionCreationCommand {
                key: request.command_key.clone(),
                fingerprint: Self::document_request_digest(request)?,
                execution: None,
            };
            if let Some((Some(content), Some(source))) =
                command.prepared_input(self.ctx.data_home()).await?
            {
                return Ok((content, source));
            }
        }
        uuid::Uuid::parse_str(&request.draft_id)?;
        let host = self.input_host_id().await?;
        let (workspace, session, model_id) = match &request.target {
            InputTarget::Existing { session_id, .. } => {
                let config = self.agent_configuration(session_id).await?;
                ensure!(
                    request.expected_configuration_revision == Some(config.revision),
                    "configuration_revision_conflict"
                );
                (
                    Some(PathBuf::from(config.binding.workspace.canonical_path)),
                    Some(session_id.as_str()),
                    config.execution.model_id,
                )
            }
            InputTarget::New { binding, execution } => {
                ensure!(
                    request.expected_configuration_revision.is_none(),
                    "new sessions have no configuration revision"
                );
                let project_path = match &binding.project {
                    Some(crate::api::SidecarProjectContext::Existing { project_id }) => {
                        let project =
                            ProjectData::find_by_id(self.ctx.data_home().db_pool(), project_id)
                                .await?;
                        ensure!(
                            project.extra_data.get("archived") != Some(&Value::Bool(true)),
                            "project is archived"
                        );
                        project.root_path
                    }
                    Some(crate::api::SidecarProjectContext::Draft { root_path, .. }) => {
                        Some(root_path.clone())
                    }
                    None => None,
                };
                (
                    binding
                        .workspace_dir
                        .as_ref()
                        .map(PathBuf::from)
                        .or_else(|| project_path.map(PathBuf::from)),
                    None,
                    execution.model_id.clone(),
                )
            }
        };
        let model = ModelData::find_by_id(self.ctx.data_home().db_pool(), &model_id).await?;
        ensure!(
            !request
                .document
                .resources
                .values()
                .any(|r| matches!(r, Resource::ImageAttachment { .. }))
                || model.capabilities.supports_image_input(),
            "selected model does not support image input"
        );
        let mut document = request.document.clone();
        let mut files = BTreeMap::new();
        let mut text_files = std::collections::BTreeSet::new();
        let mut total = 0;
        for resource in document.resources.values_mut() {
            if let Resource::ConversationReference {
                session_id,
                boundary,
                ..
            } = resource
            {
                let now = self.conversation_boundary(session_id).await?;
                ensure!(
                    now.store_generation == boundary.store_generation
                        && now.history_revision == boundary.history_revision,
                    "resource_boundary_changed"
                );
                ensure!(
                    boundary.through_commit_seq <= now.through_commit_seq
                        && boundary.through_message_seq <= now.through_message_seq
                        && boundary.through_message_seq >= 0
                        && boundary.through_commit_seq >= 0,
                    "invalid conversation boundary"
                );
            }
            if let Resource::DirectoryReference { host_id, path, .. } = resource {
                ensure!(*host_id == host, "resource belongs to a different host");
                let resolved =
                    tokio::fs::canonicalize(if std::path::Path::new(path).is_absolute() {
                        PathBuf::from(&*path)
                    } else {
                        workspace
                            .as_ref()
                            .ok_or_else(|| {
                                anyhow::anyhow!(
                                    "relative resource paths require a selected workspace"
                                )
                            })?
                            .join(&*path)
                    })
                    .await?;
                ensure!(resolved.is_dir(), "directory reference is not a directory");
                *path = resolved.to_string_lossy().into_owned();
            }
            let text_attachment = matches!(resource, Resource::TextAttachment { .. });
            let attach = matches!(
                resource,
                Resource::TextAttachment { .. } | Resource::ImageAttachment { .. }
            );
            if let Some(source) = resource.source_mut() {
                let bytes = match source {
                    FileSource::HostPath { host_id, path } => {
                        ensure!(*host_id == host, "resource belongs to a different host");
                        let resolved =
                            tokio::fs::canonicalize(if std::path::Path::new(path).is_absolute() {
                                PathBuf::from(&*path)
                            } else {
                                workspace
                                    .as_ref()
                                    .ok_or_else(|| {
                                        anyhow::anyhow!(
                                            "relative resource paths require a selected workspace"
                                        )
                                    })?
                                    .join(&*path)
                            })
                            .await?;
                        ensure!(resolved.is_file(), "file reference is not a file");
                        *path = resolved.to_string_lossy().into_owned();
                        if attach {
                            ensure!(
                                tokio::fs::metadata(&resolved).await?.len()
                                    <= MAX_FILE_BYTES as u64,
                                "input file exceeds limit"
                            );
                            Some(tokio::fs::read(resolved).await?)
                        } else {
                            None
                        }
                    }
                    FileSource::Upload { upload_id } => Some(
                        self.read_input_upload(&request.draft_id, upload_id)
                            .await?
                            .1,
                    ),
                    FileSource::OwnedFile { file_id } => {
                        let id = session.ok_or_else(|| {
                            anyhow::anyhow!("owned files require an existing target session")
                        })?;
                        let store = self.ctx.data_home().open_session(id).await?;
                        Some(
                            resources::get_on(&mut *store.read_pool().acquire().await?, file_id)
                                .await?,
                        )
                    }
                };
                if let Some(bytes) = bytes {
                    ensure!(bytes.len() <= MAX_FILE_BYTES, "input file exceeds limit");
                    total += bytes.len();
                    ensure!(
                        total <= MAX_TOTAL_BYTES,
                        "input resources exceed total byte limit"
                    );
                    let id = blake3::hash(&bytes).to_hex().to_string();
                    if text_attachment {
                        text_files.insert(id.clone());
                    }
                    files.insert(id.clone(), bytes);
                    *source = FileSource::OwnedFile { file_id: id };
                }
            }
        }
        for resource in document.resources.values() {
            if let Resource::ImageAttachment {
                source: FileSource::OwnedFile { file_id },
                ..
            } = resource
            {
                let bytes = &files[file_id];
                let mut reader =
                    image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
                reader.limits(image::Limits::default());
                reader.decode()?;
            }
        }
        let content = document.compile(&files, &request.command_key)?;
        let digest = blake3::hash(&serde_json::to_vec(&content)?)
            .to_hex()
            .to_string();
        let source = InputSource {
            format: "dolores.user_document".into(),
            version: 1,
            value: json!({"document":document,"requestDigest":Self::document_request_digest(request)?,"compilerVersion":1,"configurationRevision":request.expected_configuration_revision,"contentDigest":digest}),
            files: files
                .into_iter()
                .map(|(id, data)| InputSourceFile {
                    media_type: dolores_infra::input::detect_image_mime(&data)
                        .unwrap_or(if text_files.contains(&id) {
                            "text/plain;charset=utf-8"
                        } else {
                            "application/octet-stream"
                        })
                        .into(),
                    data,
                })
                .collect(),
        };
        Ok((content, source))
    }
    pub fn document_request_digest(request: &DocumentSubmission) -> Result<String> {
        Ok(blake3::hash(&serde_json::to_vec(request)?)
            .to_hex()
            .to_string())
    }
    pub async fn document_retry_session(
        &self,
        request: &DocumentSubmission,
    ) -> Result<Option<String>> {
        let digest = Self::document_request_digest(request)?;
        let id = match &request.target {
            InputTarget::Existing { session_id, .. } => session_id.clone(),
            InputTarget::New { .. } => {
                match dolores_infra::session::SessionCreationCommand::lookup(
                    self.ctx.data_home().db_pool(),
                    &request.command_key,
                )
                .await?
                {
                    Some((prior, id)) => {
                        ensure!(prior == digest, "command_conflict");
                        id
                    }
                    None => return Ok(None),
                }
            }
        };
        if matches!(request.target, InputTarget::New { .. })
            && SessionData::find_by_id(self.ctx.data_home().db_pool(), &id)
                .await
                .is_err()
        {
            return Ok(None);
        }
        let store = self.ctx.data_home().open_session(&id).await?;
        let stored:Option<Option<String>>=sqlx::query_scalar("SELECT request_digest FROM input_sources s JOIN inputs i USING(input_id) WHERE command_key=?").bind(&request.command_key).fetch_optional(store.read_pool()).await?;
        if let Some(prior) = stored {
            ensure!(prior.as_deref() == Some(&digest), "command_conflict");
            return Ok(Some(id));
        }
        Ok(None)
    }
}
