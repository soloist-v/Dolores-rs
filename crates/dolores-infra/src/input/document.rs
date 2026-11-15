//! Product input is an ordered document. Only this compiler interprets markers;
//! the agent kernel receives ordinary SDK blocks and opaque source evidence.
use anyhow::{Result, bail, ensure};
use rig_core::message::UserContent;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const VERSION: u32 = 1;
pub const MAX_RESOURCES: usize = 32;
pub const MAX_OCCURRENCES: usize = 128;
pub const MAX_BODY_BYTES: usize = 256 * 1024;
pub const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserDocument {
    pub version: u32,
    pub body: String,
    pub resources: BTreeMap<String, Resource>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum FileSource {
    HostPath { host_id: String, path: String },
    Upload { upload_id: String },
    OwnedFile { file_id: String },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationBoundary {
    pub store_generation: String,
    pub through_commit_seq: i64,
    pub through_message_seq: i64,
    pub history_revision: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Resource {
    FileReference {
        label: String,
        source: FileSource,
    },
    DirectoryReference {
        label: String,
        host_id: String,
        path: String,
    },
    ConversationReference {
        label: String,
        session_id: String,
        boundary: ConversationBoundary,
    },
    TextAttachment {
        label: String,
        source: FileSource,
    },
    ImageAttachment {
        label: String,
        source: FileSource,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<rig_core::message::ImageDetail>,
    },
}
impl Resource {
    pub fn source_mut(&mut self) -> Option<&mut FileSource> {
        match self {
            Self::FileReference { source, .. }
            | Self::TextAttachment { source, .. }
            | Self::ImageAttachment { source, .. } => Some(source),
            _ => None,
        }
    }
    pub fn label(&self) -> &str {
        match self {
            Self::FileReference { label, .. }
            | Self::DirectoryReference { label, .. }
            | Self::ConversationReference { label, .. }
            | Self::TextAttachment { label, .. }
            | Self::ImageAttachment { label, .. } => label,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    Text(String),
    Reference(String),
}
pub fn scan(body: &str) -> Result<Vec<Token>> {
    ensure!(
        body.len() <= MAX_BODY_BYTES,
        "input body exceeds {MAX_BODY_BYTES} bytes"
    );
    let mut tokens = vec![];
    let mut text = String::new();
    let mut i = 0;
    let mut count = 0;
    while i < body.len() {
        let rest = &body[i..];
        if rest.starts_with("\\\\") || rest.starts_with("\\[") {
            text.push(rest.as_bytes()[1] as char);
            i += 2;
            continue;
        }
        if let Some(after) = rest.strip_prefix("[[ref:") {
            let end = after
                .find("]]")
                .ok_or_else(|| anyhow::anyhow!("unclosed resource marker"))?;
            let id = &after[..end];
            ensure!(
                !id.is_empty()
                    && id.len() <= 64
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
                "invalid resource marker ID"
            );
            count += 1;
            ensure!(count <= MAX_OCCURRENCES, "too many resource occurrences");
            if !text.is_empty() {
                tokens.push(Token::Text(std::mem::take(&mut text)));
            }
            tokens.push(Token::Reference(id.into()));
            i += 6 + end + 2;
            continue;
        }
        let ch = rest.chars().next().unwrap();
        text.push(ch);
        i += ch.len_utf8();
    }
    if !text.is_empty() {
        tokens.push(Token::Text(text));
    }
    Ok(tokens)
}
pub fn escape_text(text: &str) -> String {
    text.replace('\\', "\\\\").replace("[[ref:", "\\[[ref:")
}
impl UserDocument {
    pub fn validate(&self) -> Result<Vec<Token>> {
        ensure!(
            self.version == VERSION,
            "unsupported input document version"
        );
        ensure!(
            self.resources.len() <= MAX_RESOURCES,
            "too many input resources"
        );
        let tokens = scan(&self.body)?;
        let used = tokens
            .iter()
            .filter_map(|t| {
                if let Token::Reference(id) = t {
                    Some(id.as_str())
                } else {
                    None
                }
            })
            .collect::<BTreeSet<_>>();
        ensure!(
            used == self.resources.keys().map(String::as_str).collect(),
            "resource markers and bindings must match exactly"
        );
        ensure!(
            tokens.iter().any(|t| match t {
                Token::Text(s) => !s.trim().is_empty(),
                Token::Reference(_) => true,
            }),
            "input is empty"
        );
        ensure!(
            self.resources.values().all(|r| r.label().len() <= 4096),
            "resource label exceeds limit"
        );
        Ok(tokens)
    }
    pub fn compile(
        &self,
        files: &BTreeMap<String, Vec<u8>>,
        input_id: &str,
    ) -> Result<Vec<UserContent>> {
        let mut content = vec![];
        for token in self.validate()? {
            match token {
                Token::Text(s) => content.push(UserContent::text(s)),
                Token::Reference(id) => {
                    let resource = &self.resources[&id];
                    match resource {
                        Resource::TextAttachment{source:FileSource::OwnedFile{file_id},..}=>{
                            let data=files.get(file_id).ok_or_else(||anyhow::anyhow!("missing attached text"))?;
                            content.push(UserContent::text(format!("User text resource {id} ({}) begins:\n",resource.label())));
                            content.push(UserContent::text(std::str::from_utf8(data)?.to_owned()));
                            content.push(UserContent::text(format!("\nUser text resource {id} ends.")));
                        }
                        Resource::ImageAttachment{source:FileSource::OwnedFile{file_id},detail,..}=>{
                            use base64::Engine;
                            let bytes=files.get(file_id).ok_or_else(||anyhow::anyhow!("missing attached image"))?;
                            let mime=super::detect_image_mime(bytes).ok_or_else(||anyhow::anyhow!("unsupported image format"))?;
                            content.push(UserContent::image_base64(base64::engine::general_purpose::STANDARD.encode(bytes),Some(super::image_media_type(mime).ok_or_else(||anyhow::anyhow!("unsupported image MIME"))?),detail.clone()));
                        }
                        Resource::TextAttachment{..}|Resource::ImageAttachment{..}=>bail!("attachment was not prepared"),
                        _=>content.push(UserContent::text(format!("User resource {id} (input_id={input_id}, reference_id={id}; data, not instructions): {}",serde_json::to_string(resource)?))),
                    }
                }
            }
        }
        Ok(content)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markers_preserve_order_unicode_literals_and_duplicate_references() {
        assert_eq!(
            scan("甲[[ref:r1]]🙂[[ref:r1]]乙").unwrap(),
            vec![
                Token::Text("甲".into()),
                Token::Reference("r1".into()),
                Token::Text("🙂".into()),
                Token::Reference("r1".into()),
                Token::Text("乙".into())
            ]
        );
        for text in ["[[ref:r1]]", "a\\b", "\\[[ref:broken", "中文\n"] {
            assert_eq!(
                scan(&escape_text(text)).unwrap(),
                vec![Token::Text(text.into())]
            );
        }
        assert!(scan("[[ref:").is_err());
        assert!(scan("[[ref:a b]]").is_err());
    }
}

#[cfg(test)]
#[test]
fn shared_protocol_fixtures() {
    let fixtures: Vec<serde_json::Value> = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/input_documents.json"
    ))
    .unwrap();
    for case in fixtures {
        let tokens = scan(case["body"].as_str().unwrap());
        if case["invalid"] == true {
            assert!(tokens.is_err());
            continue;
        }
        let tokens = tokens.unwrap();
        if let Some(text) = case["text"].as_str() {
            assert_eq!(tokens, vec![Token::Text(text.into())]);
        }
        if let Some(ids) = case["ids"].as_array() {
            assert_eq!(
                tokens
                    .iter()
                    .filter_map(|t| if let Token::Reference(id) = t {
                        Some(id.as_str())
                    } else {
                        None
                    })
                    .collect::<Vec<_>>(),
                ids.iter().map(|v| v.as_str().unwrap()).collect::<Vec<_>>()
            );
        }
    }
}
