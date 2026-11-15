use super::*;
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputUpload {
    pub upload_id: String,
    pub draft_id: String,
    pub label: String,
    pub mime: String,
    pub file_id: String,
    pub byte_length: usize,
    pub created_at: i64,
}
impl CoreService {
    pub async fn input_host_id(&self) -> Result<String> {
        let path = self.ctx.data_home().root().join("input-host-id");
        if let Ok(id) = tokio::fs::read_to_string(&path).await {
            uuid::Uuid::parse_str(&id)?;
            return Ok(id);
        }
        let candidate = uuid::Uuid::now_v7().to_string();
        let mut file = tempfile::NamedTempFile::new_in(self.ctx.data_home().root())?;
        use std::io::Write;
        file.write_all(candidate.as_bytes())?;
        file.as_file().sync_all()?;
        match file.persist_noclobber(&path) {
            Ok(_) => {}
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.error.into()),
        }
        let id = tokio::fs::read_to_string(path).await?;
        uuid::Uuid::parse_str(&id)?;
        Ok(id)
    }
    pub async fn upload_input_resource(
        &self,
        draft: &str,
        label: &str,
        mime: &str,
        data: Vec<u8>,
    ) -> Result<InputUpload> {
        uuid::Uuid::parse_str(draft)?;
        ensure!(data.len() <= MAX_FILE_BYTES, "input file exceeds limit");
        ensure!(
            label.len() <= 4096 && mime.len() < 256,
            "invalid upload metadata"
        );
        let directory = self.ctx.data_home().root().join("input-uploads");
        tokio::fs::create_dir_all(&directory).await?;
        let id = uuid::Uuid::now_v7().to_string();
        let upload = InputUpload {
            upload_id: id.clone(),
            draft_id: draft.into(),
            label: label.into(),
            mime: mime.into(),
            file_id: blake3::hash(&data).to_hex().to_string(),
            byte_length: data.len(),
            created_at: chrono::Utc::now().timestamp(),
        };
        let temp = tempfile::NamedTempFile::new_in(&directory)?;
        tokio::fs::write(temp.path(), data).await?;
        temp.as_file().sync_all()?;
        temp.persist(directory.join(&id)).map_err(|e| e.error)?;
        let manifest = tempfile::NamedTempFile::new_in(&directory)?;
        tokio::fs::write(manifest.path(), serde_json::to_vec(&upload)?).await?;
        manifest.as_file().sync_all()?;
        manifest
            .persist(directory.join(format!("{id}.json")))
            .map_err(|e| e.error)?;
        // Staging leases are separate from accepted session-owned files.
        let mut entries = tokio::fs::read_dir(&directory).await?;
        while let Some(entry) = entries.next_entry().await? {
            if entry
                .metadata()
                .await?
                .modified()?
                .elapsed()
                .is_ok_and(|age| age.as_secs() > 48 * 3600)
            {
                let _ = tokio::fs::remove_file(entry.path()).await;
            }
        }
        Ok(upload)
    }
    pub async fn read_input_upload(&self, draft: &str, id: &str) -> Result<(String, Vec<u8>)> {
        uuid::Uuid::parse_str(draft)?;
        uuid::Uuid::parse_str(id)?;
        let directory = self.ctx.data_home().root().join("input-uploads");
        let upload: InputUpload =
            serde_json::from_slice(&tokio::fs::read(directory.join(format!("{id}.json"))).await?)?;
        ensure!(upload.draft_id == draft, "upload belongs to another draft");
        ensure!(
            chrono::Utc::now().timestamp() - upload.created_at <= 24 * 3600,
            "input upload expired"
        );
        let bytes = tokio::fs::read(directory.join(id)).await?;
        ensure!(
            bytes.len() == upload.byte_length
                && blake3::hash(&bytes).to_hex().as_str() == upload.file_id,
            "corrupt input upload"
        );
        Ok((
            dolores_infra::input::detect_image_mime(&bytes)
                .unwrap_or(&upload.mime)
                .into(),
            bytes,
        ))
    }
    pub async fn prepare_path_upload(&self, draft: &str, path: &str) -> Result<InputUpload> {
        let metadata = tokio::fs::metadata(path).await?;
        ensure!(
            metadata.is_file() && metadata.len() <= MAX_FILE_BYTES as u64,
            "invalid attachment file"
        );
        self.upload_input_resource(
            draft,
            std::path::Path::new(path)
                .file_name()
                .and_then(|x| x.to_str())
                .unwrap_or("file"),
            "application/octet-stream",
            tokio::fs::read(path).await?,
        )
        .await
    }
}
