//! Capture accepted attachments losslessly; materialize files only for model input.
use super::*;
use rig_core::message::{DocumentData, Message};

pub async fn capture_user_content(
    input: Vec<UserContent>,
    private: &PrivateDir,
    run: &str,
) -> Result<Vec<UserContent>> {
    let _ = (private, run);
    let mut value = serde_json::json!({"role":"user","content":input});
    for slot in crate::storage::conversation::codec::content_slots(&value) {
        let source = value.pointer(&slot).unwrap();
        if source["type"] == "url" {
            let bytes =
                read_media_url(source["value"].as_str().context("invalid attachment URL")?).await?;
            *value.pointer_mut(&slot).unwrap() = serde_json::json!({"type":"raw","value":bytes});
        }
    }
    let Message::User { content } = serde_json::from_value(value)? else {
        unreachable!()
    };
    Ok(content)
}

/// Stateless SDK attachment preparation. The authoritative message keeps its document
/// bytes; private working files can be recreated after export/import or cleanup.
pub async fn prepare_documents(messages: &mut [Message], private: &PrivateDir) -> Result<()> {
    for message in messages {
        let Message::User { content } = message else {
            continue;
        };
        for part in content {
            let UserContent::Document(document) = part else {
                continue;
            };
            let mime = document
                .media_type
                .as_ref()
                .map(MimeType::to_mime_type)
                .unwrap_or("application/octet-stream");
            match &document.data {
                DocumentData::Text(text) => {
                    *part = UserContent::text(inlined_file_text(None, mime, text))
                }
                DocumentData::File(DocumentSourceKind::Raw(bytes)) => {
                    let directory = private.root().join("documents");
                    tokio::fs::create_dir_all(&directory).await?;
                    let path = directory.join(format!("{}.bin", blake3::hash(bytes).to_hex()));
                    let valid = tokio::fs::read(&path)
                        .await
                        .is_ok_and(|existing| existing == *bytes);
                    if !valid {
                        let file = tempfile::NamedTempFile::new_in(&directory)?;
                        tokio::fs::write(file.path(), bytes).await?;
                        file.persist(&path).map_err(|e| e.error)?;
                    }
                    let text = if is_small_text_source(&path, mime, bytes.len() as u64).await? {
                        read_text_file(&path)
                            .await?
                            .map(|text| inlined_file_text(None, mime, &text))
                    } else {
                        None
                    };
                    *part = UserContent::text(text.unwrap_or_else(|| {
                        file_reference_text(
                            None,
                            mime,
                            &path.as_posix_path(),
                            Some(bytes.len() as u64),
                        )
                    }));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Obtain external bytes at acceptance/request boundaries. Errors never hide media.
pub async fn read_media_url(url: &str) -> Result<Vec<u8>> {
    let parsed = url::Url::parse(url).context("invalid media URL")?;
    match parsed.scheme() {
        "file" => Ok(tokio::fs::read(
            parsed
                .to_file_path()
                .map_err(|_| anyhow::anyhow!("invalid local file URL"))?,
        )
        .await?),
        "http" | "https" => Ok(reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(60))
            .build()?
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?
            .to_vec()),
        _ => bail!("unsupported media URL scheme"),
    }
}
/// Preserve noncanonical base64 spelling without retaining it in SQLite or
/// changing SDK native-item fingerprints. The companion is session-owned too.
pub(crate) async fn original_media_text(url: &str, bytes: &[u8]) -> Result<Option<String>> {
    let url = url::Url::parse(url)?;
    if url.scheme() != "file" {
        return Ok(None);
    }
    let Some(id) = url
        .query_pairs()
        .find(|(key, _)| key == "source_text")
        .map(|(_, id)| id.into_owned())
    else {
        return Ok(None);
    };
    let path = url
        .to_file_path()
        .map_err(|_| anyhow::anyhow!("invalid managed file URL"))?;
    let root = path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .context("invalid managed file URL")?;
    let store = crate::storage::conversation::files::FileStore::new(root);
    let data = tokio::fs::read(store.path(&id)?).await?;
    anyhow::ensure!(
        blake3::hash(&data).to_hex().as_str() == id,
        "source text failed content verification"
    );
    let text = String::from_utf8(data)?;
    anyhow::ensure!(
        base64::engine::general_purpose::STANDARD.decode(text.trim())? == bytes,
        "source text disagrees with image bytes"
    );
    Ok(Some(text))
}

/// Resolve managed media only for the outgoing SDK request. Canonical messages
/// remain untouched; all current-context images participate in every request.
pub async fn prepare_media(
    messages: &mut [Message],
    profile: &crate::model::ModelProfile,
) -> Result<()> {
    for message in messages {
        let mut value = serde_json::to_value(&*message)?;
        for slot in crate::storage::conversation::codec::content_slots(&value) {
            if !slot.ends_with("/data") {
                continue;
            }
            let part = value.pointer(slot.rsplit_once('/').unwrap().0).unwrap();
            if part["type"] != "image" {
                continue;
            }
            anyhow::ensure!(
                profile
                    .capabilities
                    .modalities
                    .input
                    .contains(&crate::model::ModelModality::Image),
                "selected model does not support images in the current context"
            );
            let source = value.pointer(&slot).unwrap();
            let raw = source["type"] == "raw"
                || source["value"]
                    .as_str()
                    .and_then(|u| url::Url::parse(u).ok())
                    .is_some_and(|u| u.scheme() == "file" && u.fragment() == Some("raw"));
            let mut original = None;
            let bytes = match source["type"].as_str() {
                Some("url") => {
                    let url = source["value"].as_str().context("invalid image URL")?;
                    // Managed files are content-addressed; validate before transmission.
                    let bytes = read_media_url(url).await?;
                    original = original_media_text(url, &bytes).await?;
                    if let Ok(parsed) = url::Url::parse(url) {
                        if let Ok(path) = parsed.to_file_path() {
                            if path
                                .parent()
                                .and_then(Path::parent)
                                .and_then(Path::file_name)
                                .is_some_and(|p| p == "files")
                            {
                                let id = path
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .context("invalid managed file")?;
                                anyhow::ensure!(
                                    blake3::hash(&bytes).to_hex().as_str() == id,
                                    "image file failed content verification"
                                );
                            }
                        }
                    }
                    bytes
                }
                Some("raw") => serde_json::from_value::<Vec<u8>>(source["value"].clone())?,
                Some("base64") => {
                    let text = source["value"].as_str().context("invalid image base64")?;
                    original = Some(text.to_owned());
                    base64::engine::general_purpose::STANDARD.decode(text.trim())?
                }
                Some("fileId") => continue,
                _ => bail!("image has no available bytes"),
            };
            *value.pointer_mut(&slot).unwrap() = if raw {
                serde_json::json!({"type":"raw","value":bytes})
            } else {
                serde_json::json!({"type":"base64","value":original.unwrap_or_else(||base64::engine::general_purpose::STANDARD.encode(bytes))})
            };
        }
        *message = serde_json::from_value(value)?;
    }
    Ok(())
}
