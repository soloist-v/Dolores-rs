//! Versioned SDK codec. Only declared content slots are externalized; opaque
//! provider values, tool arguments and arbitrary JSON are never traversed.
use super::resources;
use anyhow::{Result, bail, ensure};
use base64::Engine;
use rig_core::message::Message;
use serde_json::{Value, json};
use sqlx::SqliteConnection;

pub fn content_slots(value: &Value) -> Vec<String> {
    fn parts(value: &Value, path: &str, out: &mut Vec<String>) {
        let Some(items) = value.as_array() else {
            return;
        };
        for (i, part) in items.iter().enumerate() {
            let root = format!("{path}/{i}");
            if part.get("native").is_some_and(|v| !v.is_null()) {
                out.push(format!("{root}/native"));
            }
            match part.get("type").and_then(Value::as_str) {
                Some("image" | "audio" | "video" | "document") => {
                    if part.get("data").is_some() {
                        out.push(format!("{root}/data"));
                    }
                }
                Some("opaque") if part.get("item").is_some() => out.push(format!("{root}/item")),
                Some("text") => {
                    if part.get("text").is_some() {
                        out.push(format!("{root}/text"));
                    }
                }
                Some("toolresult") => parts(&part["content"], &format!("{root}/content"), out),
                _ => {}
            }
        }
    }
    let mut out = vec![];
    if value.get("native").is_some_and(|v| !v.is_null()) {
        out.push("/native".into());
    }
    parts(&value["content"], "/content", &mut out);
    out
}
pub async fn encode(
    connection: &mut SqliteConnection,
    message: &Message,
) -> Result<(Value, Vec<(String, String)>)> {
    encode_value(connection, serde_json::to_value(message)?).await
}
pub(crate) async fn encode_value(
    connection: &mut SqliteConnection,
    value: Value,
) -> Result<(Value, Vec<(String, String)>)> {
    encode_slots(connection, value, true).await
}
pub(crate) async fn upgrade_v1(
    connection: &mut SqliteConnection,
    value: Value,
) -> Result<(Value, Vec<(String, String)>)> {
    encode_slots(connection, value, false).await
}
async fn encode_slots(
    connection: &mut SqliteConnection,
    mut value: Value,
    capture_urls: bool,
) -> Result<(Value, Vec<(String, String)>)> {
    let slots = content_slots(&value);
    let mut refs = vec![];
    for path in slots {
        let source = value.pointer(&path).unwrap();
        if let Some(id) = source
            .get("$file")
            .or_else(|| source.get("$resource"))
            .and_then(Value::as_str)
        {
            let id = id.to_owned();
            if let Some(original) = source["source_text"].as_str() {
                refs.push((format!("{path}@source_text"), original.to_owned()));
            }
            let source = value.pointer_mut(&path).unwrap().as_object_mut().unwrap();
            source.remove("$resource");
            source.insert("$file".into(), json!(id));
            refs.push((path, id));
            continue;
        }
        if !capture_urls && source["type"] == "url" {
            continue;
        }
        let part = value.pointer(path.rsplit_once('/').unwrap().0).unwrap();
        let mime = if path.ends_with("/native") || path.ends_with("/item") {
            "application/json".into()
        } else {
            media_type(part)
        };
        let (bytes, encoding) = if path.ends_with("/native") || path.ends_with("/item") {
            (serde_json::to_vec(source)?, "json")
        } else if let Some(text) = source.as_str() {
            if text.len() < 2048 {
                continue;
            }
            (text.as_bytes().to_vec(), "text")
        } else {
            let bytes = match source.get("type").and_then(Value::as_str) {
                Some("base64") => base64::engine::general_purpose::STANDARD.decode(
                    source["value"]
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!("invalid base64 source"))?
                        .trim(),
                )?,
                Some("raw") => serde_json::from_value::<Vec<u8>>(source["value"].clone())?,
                Some("url") => {
                    crate::input::read_media_url(
                        source["value"]
                            .as_str()
                            .ok_or_else(|| anyhow::anyhow!("invalid media URL"))?,
                    )
                    .await?
                }
                _ => continue,
            };
            let encoding = if source["type"] == "raw" {
                "raw"
            } else if source["type"] == "url"
                && source["value"]
                    .as_str()
                    .and_then(|u| url::Url::parse(u).ok())
                    .and_then(|u| u.fragment().map(str::to_owned))
                    .as_deref()
                    == Some("raw")
            {
                "raw"
            } else {
                "base64"
            };
            (bytes, encoding)
        };
        let original = if encoding == "base64" {
            if source["type"] == "base64" {
                source["value"]
                    .as_str()
                    .filter(|text| {
                        *text != base64::engine::general_purpose::STANDARD.encode(&bytes)
                    })
                    .map(str::to_owned)
            } else if source["type"] == "url" {
                crate::input::original_media_text(source["value"].as_str().unwrap(), &bytes).await?
            } else {
                None
            }
        } else {
            None
        };
        let original = if let Some(text) = original {
            Some(
                resources::put_typed(connection, text.as_bytes(), "text/plain; charset=utf-8")
                    .await?,
            )
        } else {
            None
        };
        let id = resources::put_typed(connection, &bytes, &mime).await?;
        *value.pointer_mut(&path).unwrap() = json!({"$file":id,"encoding":encoding});
        if let Some(original) = original {
            value.pointer_mut(&path).unwrap()["source_text"] = json!(original);
            refs.push((format!("{path}@source_text"), original));
        }
        refs.push((path, id));
    }
    Ok((value, refs))
}
pub async fn decode(
    connection: &mut SqliteConnection,
    value: Value,
    codec: &str,
    version: i64,
) -> Result<Message> {
    if codec != "rig.message" || !matches!(version, 1 | 2) {
        bail!("unsupported conversation content codec {codec}/{version}");
    }
    let value = decode_value(connection, value).await?;
    let decoded: Message = serde_json::from_value(value.clone())?;
    ensure!(
        serde_json::to_value(&decoded)? == value,
        "unsupported or lossy SDK message encoding"
    );
    Ok(decoded)
}
pub(crate) async fn decode_value(connection: &mut SqliteConnection, value: Value) -> Result<Value> {
    decode_for(connection, value, false).await
}
pub(crate) async fn decode_history(
    connection: &mut SqliteConnection,
    value: Value,
    codec: &str,
    version: i64,
) -> Result<Message> {
    ensure!(
        codec == "rig.message" && matches!(version, 1 | 2),
        "unsupported conversation codec"
    );
    Ok(serde_json::from_value(
        decode_for(connection, value, true).await?,
    )?)
}
async fn decode_for(
    connection: &mut SqliteConnection,
    mut value: Value,
    history: bool,
) -> Result<Value> {
    let slots = content_slots(&value);
    for path in slots {
        if history && (path.ends_with("/native") || path.ends_with("/item")) {
            if path.ends_with("/native") {
                let (parent, key) = path.rsplit_once('/').unwrap();
                value
                    .pointer_mut(parent)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .remove(key);
            } else {
                *value.pointer_mut(&path).unwrap() = Value::Null;
            }
            continue;
        }
        let source = value.pointer(&path).unwrap();
        let Some(hash) = source
            .get("$file")
            .or_else(|| source.get("$resource"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let image = path.ends_with("/data")
            && value
                .pointer(path.rsplit_once('/').unwrap().0)
                .is_some_and(|p| p["type"] == "image");
        let restored = if image
            || (history
                && path.ends_with("/data")
                && source["encoding"] != "text"
                && source["encoding"] != "json")
        {
            let path = resources::path_on(connection, hash).await?;
            {
                let mut url = url::Url::from_file_path(&path)
                    .map_err(|_| anyhow::anyhow!("invalid managed image path"))?;
                url.set_fragment(Some(source["encoding"].as_str().unwrap_or("base64")));
                if let Some(original) = source["source_text"].as_str() {
                    url.query_pairs_mut().append_pair("source_text", original);
                }
                json!({"type":"url","value":url.as_str()})
            }
        } else {
            let bytes = resources::get_on(connection, hash).await?;
            if let Some(original) = source["source_text"].as_str() {
                json!({"type":"base64","value":String::from_utf8(resources::get_on(connection,original).await?)?})
            } else {
                match source["encoding"].as_str() {
                    Some("json") => serde_json::from_slice(&bytes)?,
                    Some("text") => Value::String(String::from_utf8(bytes)?),
                    Some("base64") => {
                        json!({"type":"base64","value":base64::engine::general_purpose::STANDARD.encode(bytes)})
                    }
                    Some("raw") => json!({"type":"raw","value":bytes}),
                    _ => bail!("unsupported file encoding at {path}"),
                }
            }
        };
        *value.pointer_mut(&path).unwrap() = restored;
    }
    Ok(value)
}

pub fn text(message: &Message) -> String {
    use rig_core::message::{AssistantContent, UserContent};
    match message {
        Message::System { content } => content.clone(),
        Message::User { content } => content
            .iter()
            .filter_map(|p| {
                if let UserContent::Text(t) = p {
                    Some(t.text.as_str())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Message::Assistant(a) => a
            .content
            .iter()
            .filter_map(|p| match p {
                AssistantContent::Text(t) => Some(t.text.as_str()),
                AssistantContent::Reasoning(r) => Some(r.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn media_type(part: &Value) -> String {
    use rig_core::message::{
        AudioMediaType, DocumentMediaType, ImageMediaType, MimeType, VideoMediaType,
    };
    fn mime<T: serde::de::DeserializeOwned + MimeType>(value: &Value) -> Option<String> {
        serde_json::from_value::<T>(value.clone())
            .ok()
            .map(|m| m.to_mime_type().to_owned())
    }
    match part["type"].as_str() {
        Some("image") => {
            mime::<ImageMediaType>(&part["media_type"]).unwrap_or_else(|| "image/png".into())
        }
        Some("audio") => mime::<AudioMediaType>(&part["media_type"])
            .unwrap_or_else(|| "application/octet-stream".into()),
        Some("video") => mime::<VideoMediaType>(&part["media_type"])
            .unwrap_or_else(|| "application/octet-stream".into()),
        Some("document") => mime::<DocumentMediaType>(&part["media_type"])
            .unwrap_or_else(|| "application/octet-stream".into()),
        Some("text") => "text/plain; charset=utf-8".into(),
        _ => "application/json".into(),
    }
}
