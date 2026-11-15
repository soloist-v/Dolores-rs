//! Typed input evidence and its dependency closure; arbitrary JSON is never scanned.
use super::resources;
use anyhow::{Result, ensure};
use dolores_core::agent::InputSource;
use serde_json::{Value, json};
use sqlx::SqliteConnection;
pub async fn publish(connection: &mut SqliteConnection, source: &InputSource) -> Result<String> {
    let mut encoded = json!({"format":source.format,"version":source.version,"value":source.value});
    let mut files = vec![];
    let mut dependencies = vec![];
    for file in &source.files {
        let id = resources::put_typed(connection, &file.data, &file.media_type).await?;
        files.push(json!({"media_type":file.media_type,"data":{"$file":id}}));
        dependencies.push(id);
    }
    if !files.is_empty() {
        encoded["files"] = json!(files);
    }
    let hash = resources::put_json(connection, &encoded).await?;
    for id in dependencies {
        resources::link(connection, &hash, &id).await?;
    }
    Ok(hash)
}
pub async fn restore(connection: &mut SqliteConnection, mut value: Value) -> Result<InputSource> {
    if let Some(files) = value.get_mut("files").and_then(Value::as_array_mut) {
        for file in files {
            if let Some(id) = file["data"]["$file"].as_str() {
                use base64::Engine;
                file["data"] = json!(
                    base64::engine::general_purpose::STANDARD
                        .encode(resources::get_on(connection, id).await?)
                );
            }
        }
    }
    let source: InputSource = serde_json::from_value(value)?;
    if source.format == "dolores.user_document" {
        let document: crate::input::document::UserDocument =
            serde_json::from_value(source.value["document"].clone())?;
        document.validate()?;
        for resource in document.resources.values() {
            if let crate::input::document::Resource::TextAttachment {
                source: crate::input::document::FileSource::OwnedFile { file_id },
                ..
            }
            | crate::input::document::Resource::ImageAttachment {
                source: crate::input::document::FileSource::OwnedFile { file_id },
                ..
            }
            | crate::input::document::Resource::FileReference {
                source: crate::input::document::FileSource::OwnedFile { file_id },
                ..
            } = resource
            {
                ensure!(
                    source
                        .files
                        .iter()
                        .any(|f| blake3::hash(&f.data).to_hex().as_str() == file_id),
                    "input resource dependency is absent"
                );
            }
        }
    }
    Ok(source)
}

/// Evidence must explain the exact accepted SDK blocks; recovery does not recompile history.
pub fn validate_message(
    source: &InputSource,
    input_id: &str,
    message: &rig_core::message::Message,
) -> Result<()> {
    if source.format != "dolores.user_document" {
        return Ok(());
    }
    ensure!(
        source.version == 1 && source.value["compilerVersion"] == 1,
        "unsupported input compiler version"
    );
    let document: crate::input::document::UserDocument =
        serde_json::from_value(source.value["document"].clone())?;
    let files = source
        .files
        .iter()
        .map(|f| (blake3::hash(&f.data).to_hex().to_string(), f.data.clone()))
        .collect();
    let compiled = document.compile(&files, input_id)?;
    let rig_core::message::Message::User { content } = message else {
        anyhow::bail!("document source requires a user message")
    };
    ensure!(
        serde_json::to_value(&compiled)? == serde_json::to_value(content)?,
        "input source disagrees with accepted content"
    );
    ensure!(
        source.value["contentDigest"].as_str()
            == Some(
                blake3::hash(&serde_json::to_vec(content)?)
                    .to_hex()
                    .as_str()
            ),
        "input content digest mismatch"
    );
    Ok(())
}
