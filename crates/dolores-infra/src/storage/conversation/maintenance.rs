use super::{
    files::{self, FileStore},
    resources, schema,
};
use anyhow::{Context, Result, ensure};
use sqlx::SqlitePool;
use std::{
    io::{Read, Write},
    path::Path,
};

/// A consistent SQLite snapshot and its immutable files form one ZIP archive.
/// Holding the file fence pins bytes while concurrent commits await publication.
pub async fn export(pool: &SqlitePool, destination: &Path) -> Result<()> {
    ensure!(!destination.exists(), "export destination already exists");
    let store = FileStore::for_pool(pool)?;
    let _pin = store.lock().await?;
    let staging = tempfile::tempdir()?;
    let database = staging.path().join("conversation.db");
    sqlx::query("VACUUM INTO ?")
        .bind(database.to_string_lossy().as_ref())
        .execute(pool)
        .await?;
    let snapshot = SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&database)
            .foreign_keys(true),
    )
    .await?;
    prune_index(&snapshot).await?;
    let ids: Vec<(String, i64, String)> =
        sqlx::query_as("SELECT file_id,byte_length,relative_path FROM files ORDER BY file_id")
            .fetch_all(&snapshot)
            .await?;
    snapshot.close().await;
    let temporary =
        tempfile::NamedTempFile::new_in(destination.parent().context("missing archive parent")?)?;
    let mut archive = zip::ZipWriter::new(temporary.reopen()?);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    archive.start_file("manifest.json", options)?;
    archive.write_all(br#"{"format":"dolores.conversation","version":1,"schema_version":6}"#)?;
    archive.start_file("conversation.db", options)?;
    std::io::copy(&mut std::fs::File::open(&database)?, &mut archive)?;
    for (id, size, path) in ids {
        ensure!(
            path == FileStore::relative(&id)?,
            "invalid file catalog path"
        );
        archive.start_file(path, options)?;
        archive.write_all(&store.read(&id, size.try_into()?)?)?;
    }
    archive.finish()?.sync_all()?;
    temporary
        .persist_noclobber(destination)
        .map_err(|e| e.error)?;
    files::sync_directory(destination.parent().unwrap())?;
    Ok(())
}

/// Extract only canonical entries into a private directory. Nothing from an
/// archive can select an absolute path, symlink, or preexisting host file.
pub async fn import(source: &Path, destination: &Path, new_session: &str) -> Result<()> {
    ensure!(!destination.exists(), "import destination already exists");
    let parent = destination.parent().context("missing import parent")?;
    let _files = FileStore::new(parent).lock().await?;
    let staging = tempfile::tempdir_in(parent)?;
    let prepared = staging.path().join("conversation.db");
    let mut source_file = std::fs::File::open(source)?;
    let mut header = [0u8; 16];
    let is_sqlite = source_file.read_exact(&mut header).is_ok() && &header == b"SQLite format 3\0";
    drop(source_file);
    if is_sqlite {
        // Old archives were self-contained SQLite files. Convert privately;
        // their original bytes are never rewritten by import.
        std::fs::copy(source, &prepared)?;
        let old = SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&prepared)
                .read_only(true),
        )
        .await?;
        let version = schema::version(&old).await?;
        ensure!(
            matches!(version, 0 | 2),
            "a v3 database alone is not a complete conversation archive"
        );
        let identity = if version == 2 {
            sqlx::query_scalar::<_, String>("SELECT session_id FROM session_meta")
                .fetch_one(&old)
                .await?
        } else {
            new_session.to_owned()
        };
        old.close().await;
        super::migration::migrate(&prepared, &identity).await?;
    } else {
        let mut archive = zip::ZipArchive::new(std::fs::File::open(source)?)?;
        let mut seen = std::collections::HashSet::new();
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index)?;
            let name = entry.name().to_owned();
            ensure!(seen.insert(name.clone()), "duplicate archive entry");
            ensure!(
                entry
                    .unix_mode()
                    .is_none_or(|mode| mode & 0o170000 != 0o120000),
                "archive symlinks are forbidden"
            );
            ensure!(
                entry.size() <= 4 * 1024 * 1024 * 1024,
                "archive entry exceeds supported size"
            );
            if name == "manifest.json" {
                ensure!(entry.size() < 4096, "invalid archive manifest");
                let mut bytes = vec![];
                entry.read_to_end(&mut bytes)?;
                let manifest: serde_json::Value = serde_json::from_slice(&bytes)?;
                ensure!(
                    manifest["format"] == "dolores.conversation"
                        && manifest["version"] == 1
                        && matches!(manifest["schema_version"].as_i64(), Some(3 | 4 | 5 | 6)),
                    "unsupported archive format"
                );
            } else if name == "conversation.db" {
                let mut file = std::fs::File::create(&prepared)?;
                std::io::copy(&mut entry, &mut file)?;
                file.sync_all()?;
            } else {
                let id = name.rsplit('/').next().unwrap_or("");
                ensure!(
                    name == FileStore::relative(id)?,
                    "invalid archive file path"
                );
                let path = staging.path().join(&name);
                std::fs::create_dir_all(path.parent().unwrap())?;
                let mut file = std::fs::File::create(&path)?;
                std::io::copy(&mut entry, &mut file)?;
                file.sync_all()?;
            }
        }
        ensure!(
            seen.contains("manifest.json") && seen.contains("conversation.db"),
            "incomplete conversation archive"
        );
    }
    let imported = crate::database::crud::open_sqlite_pool(&prepared).await?;
    if schema::version(&imported).await? == 3 {
        schema::upgrade_cooperation(&imported).await?;
    }
    if schema::version(&imported).await? == 4 {
        schema::upgrade_file_changes(&imported).await?;
    }
    if schema::version(&imported).await? == 5 {
        schema::upgrade_input_documents(&imported).await?;
    }
    ensure!(
        schema::version(&imported).await? == schema::VERSION,
        "unsupported archive schema"
    );
    verify(&imported).await?;
    sqlx::query("UPDATE session_meta SET session_id=?,store_generation=? WHERE singleton=1")
        .bind(new_session)
        .bind(uuid::Uuid::now_v7().to_string())
        .execute(&imported)
        .await?;
    sqlx::query("UPDATE agent_input_request SET session_id=?")
        .bind(new_session)
        .execute(&imported)
        .await?;
    if schema::version(&imported).await? == 5 {
        schema::upgrade_input_documents(&imported).await?;
    }
    schema::validate(&imported, new_session).await?;
    let rows: Vec<(String, i64)> = sqlx::query_as("SELECT file_id,byte_length FROM files")
        .fetch_all(&imported)
        .await?;
    let staged_store = FileStore::new(staging.path());
    let target_store = FileStore::new(parent);
    for (id, size) in rows {
        target_store.publish(&staged_store.read(&id, size.try_into()?)?)?;
    }
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&imported)
        .await?;
    imported.close().await;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&prepared)?
        .sync_all()?;
    tokio::fs::rename(&prepared, destination).await?;
    files::sync_directory(parent)?;
    Ok(())
}
pub async fn verify(pool: &SqlitePool) -> Result<()> {
    let check: String = sqlx::query_scalar("PRAGMA quick_check")
        .fetch_one(pool)
        .await?;
    ensure!(check == "ok", "archive integrity check failed: {check}");
    ensure!(
        sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(pool)
            .await?
            .is_empty(),
        "archive contains dangling references"
    );
    let ids: Vec<String> = sqlx::query_scalar("SELECT file_id FROM files")
        .fetch_all(pool)
        .await?;
    for id in ids {
        resources::get(pool, &id).await?;
    }
    let ids: Vec<String> = sqlx::query_scalar("SELECT message_id FROM messages ORDER BY seq")
        .fetch_all(pool)
        .await?;
    for id in ids {
        super::records::load_record_on(&mut *pool.acquire().await?, &id).await?;
        let raw: String =
            sqlx::query_scalar("SELECT content_json FROM messages WHERE message_id=?")
                .bind(&id)
                .fetch_one(pool)
                .await?;
        let value: serde_json::Value = serde_json::from_str(&raw)?;
        let mut expected = vec![];
        for slot in super::codec::content_slots(&value) {
            let source = value.pointer(&slot).unwrap();
            if let Some(id) = source
                .get("$file")
                .or_else(|| source.get("$resource"))
                .and_then(serde_json::Value::as_str)
            {
                expected.push((slot.clone(), id.to_string()));
                if let Some(original) = source["source_text"].as_str() {
                    expected.push((format!("{slot}@source_text"), original.to_string()));
                }
            }
        }
        expected.sort();
        let actual: Vec<(String, String)> = sqlx::query_as(
            "SELECT slot,file_id FROM message_file_refs WHERE message_id=? ORDER BY slot",
        )
        .bind(&id)
        .fetch_all(pool)
        .await?;
        ensure!(
            actual == expected,
            "message file references disagree with its content"
        );
    }
    super::facts::restored(pool).await?;
    Ok(())
}
async fn prune_index(pool: &SqlitePool) -> Result<Vec<String>> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE session_meta SET singleton=singleton WHERE singleton=1")
        .execute(&mut *tx)
        .await?;
    sqlx::query("CREATE TEMP TABLE retained_files(file_id TEXT PRIMARY KEY)")
        .execute(&mut *tx)
        .await?;
    sqlx::query("WITH RECURSIVE roots(file_id) AS (SELECT source_hash FROM message_input_sources UNION SELECT document_file_id FROM input_sources WHERE document_file_id IS NOT NULL UNION SELECT file_id FROM message_file_refs UNION SELECT protocol_hash FROM model_message_data WHERE protocol_hash IS NOT NULL UNION SELECT payload_hash FROM tool_invocations UNION SELECT payload_hash FROM protocol_records UNION SELECT definition_hash FROM tool_snapshots UNION SELECT blob_hash FROM tool_icons UNION SELECT blob_hash FROM icon_capture_cache UNION SELECT input_hash FROM work_records UNION SELECT specification_hash FROM request_manifests UNION SELECT payload_hash FROM work_observations UNION SELECT outcome_hash FROM runs WHERE outcome_hash IS NOT NULL UNION SELECT payload_hash FROM agent_control_records UNION SELECT payload_hash FROM legacy_archive UNION SELECT before_file_id FROM file_mutations WHERE before_file_id IS NOT NULL UNION SELECT after_file_id FROM file_mutations), reachable(file_id) AS (SELECT file_id FROM roots UNION SELECT l.dependency_file_id FROM file_links l JOIN reachable r ON l.owner_file_id=r.file_id) INSERT INTO retained_files SELECT file_id FROM reachable").execute(&mut *tx).await?;
    let removed: Vec<String> = sqlx::query_scalar(
        "SELECT file_id FROM files WHERE file_id NOT IN (SELECT file_id FROM retained_files)",
    )
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM file_links WHERE owner_file_id NOT IN (SELECT file_id FROM retained_files)",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM files WHERE file_id NOT IN (SELECT file_id FROM retained_files)")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DROP TABLE retained_files")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(removed)
}
pub async fn collect_unused(pool: &SqlitePool) -> Result<u64> {
    let store = FileStore::for_pool(pool)?;
    let _guard = store.lock().await?;
    let removed = prune_index(pool).await?;
    for id in &removed {
        match std::fs::remove_file(store.path(id)?) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    // Recover unregistered publications and interrupted staging while fenced.
    let retained: std::collections::HashSet<String> =
        sqlx::query_scalar("SELECT file_id FROM files")
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect();
    if store.root().join("files").is_dir() {
        for directory in std::fs::read_dir(store.root().join("files"))? {
            let directory = directory?;
            ensure!(
                !directory.file_type()?.is_symlink(),
                "symlink in file store"
            );
            if !directory.file_type()?.is_dir() {
                continue;
            }
            for entry in std::fs::read_dir(directory.path())? {
                let entry = entry?;
                if entry.file_type()?.is_file()
                    && !retained.contains(&entry.file_name().to_string_lossy().to_string())
                {
                    std::fs::remove_file(entry.path())?;
                }
            }
        }
    }
    Ok(removed.len() as u64)
}

pub fn export_staging() -> Result<tempfile::TempDir> {
    Ok(tempfile::tempdir()?)
}

impl super::records::ConversationData {
    /// Administrative append under the same OS ownership fence as a runtime.
    /// Reusing an identity resolves the original record, never a content update.
    pub async fn append_import(&self, pool: &SqlitePool) -> Result<i64> {
        use fs2::FileExt;
        let path = pool
            .connect_options()
            .get_filename()
            .with_extension("runtime.lock");
        let owner = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)?;
        owner.try_lock_exclusive()?;
        let _files = crate::storage::conversation::files::lock(pool).await?;
        let previous: Option<i64> =
            sqlx::query_scalar("SELECT seq FROM messages WHERE message_id=?")
                .bind(&self.message_id)
                .fetch_optional(pool)
                .await?;
        if let Some(seq) = previous {
            let previous = Self::find_by_id(pool, &seq).await?;
            let mut connection = pool.acquire().await?;
            let canonical =
                super::records::load_record_on(&mut connection, &self.message_id).await?;
            let same_message = super::codec::encode(&mut connection, &canonical.message)
                .await?
                .0
                == super::codec::encode(&mut connection, &self.message)
                    .await?
                    .0;
            ensure!(
                (self.id == 0 || self.id == seq)
                    && same_message
                    && previous.epoch == self.epoch
                    && previous.run_id == self.run_id
                    && previous.synthetic_by == self.synthetic_by
                    && previous.is_final_response == self.is_final_response
                    && previous.ts == self.ts,
                "message identity reused with different import content"
            );
            FileExt::unlock(&owner)?;
            return Ok(seq);
        }
        ensure!(
            self.id == 0,
            "import does not overwrite an existing message sequence"
        );
        let mut tx = pool.begin().await?;
        let id = self.insert_on(&mut tx).await?;
        if self.is_final_response {
            sqlx::query("INSERT INTO message_answers VALUES(?,?)")
                .bind(&self.run_id)
                .bind(&self.message_id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        FileExt::unlock(&owner)?;
        Ok(id)
    }
}
