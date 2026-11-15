use super::resources;
use crate::tools::{ToolIcon, ToolIconTheme, ToolOrigin, ToolSchema};
use anyhow::{Result, ensure};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};

#[derive(Serialize, Deserialize, Clone)]
pub struct ToolBinding {
    pub wire_name: String,
    pub origin: ToolOrigin,
    pub schema: ToolSchema,
    pub emoji: String,
    pub icons: Vec<ToolIcon>,
    pub execution_site: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolPresentation {
    pub execution_revision: i64,
    pub snapshot_id: String,
    pub display_name: String,
    pub emoji: String,
    pub icons: Vec<ToolIcon>,
}

/// Capture before a request is dispatched. Remote icon failure yields a fixed
/// fallback snapshot and never makes a tool unavailable.
pub async fn freeze(
    pool: &SqlitePool,
    request_id: &str,
    bindings: Vec<ToolBinding>,
) -> Result<Value> {
    freeze_with_provenance(pool, request_id, bindings, "captured", true).await
}
pub async fn freeze_imported(
    pool: &SqlitePool,
    request_id: &str,
    bindings: Vec<ToolBinding>,
    provenance: &str,
) -> Result<Value> {
    freeze_with_provenance(pool, request_id, bindings, provenance, false).await
}
async fn freeze_with_provenance(
    pool: &SqlitePool,
    request_id: &str,
    bindings: Vec<ToolBinding>,
    provenance: &str,
    network: bool,
) -> Result<Value> {
    let budget = std::time::Instant::now();
    let mut manifest = vec![];
    for binding in bindings {
        let mut icons = vec![];
        for icon in binding.icons.iter().take(8) {
            if !network && !icon.src.starts_with("data:") {
                continue;
            }
            if budget.elapsed() > std::time::Duration::from_millis(500) {
                break;
            }
            let key = blake3::hash(icon.src.as_bytes()).to_hex().to_string();
            let cached:Option<(String,String)>=sqlx::query_as("SELECT blob_hash,mime_type FROM icon_capture_cache WHERE source_key=? AND expires_at>?").bind(&key).bind(chrono::Utc::now().timestamp()).fetch_optional(pool).await?;
            let failed:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM icon_capture_failures WHERE source_key=? AND retry_after>?)").bind(&key).bind(chrono::Utc::now().timestamp()).fetch_one(pool).await?;
            let captured = if let Some((hash, mime)) = cached {
                Some((hash, mime))
            } else if failed {
                None
            } else {
                match capture(icon).await {
                    Ok((bytes, mime)) => {
                        let _files = crate::storage::conversation::files::lock(pool).await?;
                        let mut tx = pool.begin().await?;
                        let hash = resources::put(&mut tx, &bytes).await?;
                        sqlx::query("INSERT INTO icon_capture_cache VALUES(?,?,?,?) ON CONFLICT(source_key) DO UPDATE SET blob_hash=excluded.blob_hash,mime_type=excluded.mime_type,expires_at=excluded.expires_at")
                            .bind(&key).bind(&hash).bind(&mime).bind(chrono::Utc::now().timestamp()+300).execute(&mut *tx).await?;
                        tx.commit().await?;
                        Some((hash, mime))
                    }
                    Err(_) => {
                        sqlx::query("INSERT INTO icon_capture_failures VALUES(?,?) ON CONFLICT(source_key) DO UPDATE SET retry_after=excluded.retry_after").bind(&key).bind(chrono::Utc::now().timestamp()+300).execute(pool).await?;
                        None
                    }
                }
            };
            if let Some((hash, mime)) = captured {
                icons.push(json!({"hash":hash,"mime":mime,"theme":icon.theme,"sizes":icon.sizes}));
            }
        }
        let definition = json!({"origin":binding.origin,"schema":binding.schema});
        let snapshot = json!({"definition":definition,"name":binding.schema.name,"emoji":binding.emoji,"icons":icons,"provenance":provenance});
        let hash = blake3::hash(&serde_json::to_vec(&snapshot)?)
            .to_hex()
            .to_string();
        let _files = crate::storage::conversation::files::lock(pool).await?;
        let mut tx = pool.begin().await?;
        let definition_hash = resources::put_json(&mut tx, &definition).await?;
        sqlx::query("INSERT INTO tool_snapshots VALUES(?,?,?,?,?,?) ON CONFLICT(hash) DO NOTHING")
            .bind(&hash)
            .bind(serde_json::to_string(&binding.origin)?)
            .bind(definition_hash)
            .bind(&binding.schema.name)
            .bind(&binding.emoji)
            .bind(provenance)
            .execute(&mut *tx)
            .await?;
        for (i, icon) in icons.iter().enumerate() {
            sqlx::query("INSERT INTO tool_icons VALUES(?,?,?,?,?,?) ON CONFLICT(snapshot_hash,position) DO NOTHING")
                .bind(&hash).bind(i as i64).bind(icon["hash"].as_str().unwrap()).bind(icon["mime"].as_str().unwrap()).bind(icon["theme"].as_str()).bind(serde_json::to_string(&icon["sizes"])?).execute(&mut *tx).await?;
        }
        let existing: Option<String> = sqlx::query_scalar(
            "SELECT snapshot_hash FROM request_tools WHERE request_id=? AND wire_name=?",
        )
        .bind(request_id)
        .bind(&binding.wire_name)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(existing) = existing {
            ensure!(existing == hash, "frozen request tool binding changed");
        } else {
            sqlx::query("INSERT INTO request_tools VALUES(?,?,?,?)")
                .bind(request_id)
                .bind(&binding.wire_name)
                .bind(&hash)
                .bind(&binding.execution_site)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        manifest.push(json!({"wire_name":binding.wire_name,"snapshot":hash,"execution_site":binding.execution_site}));
    }
    Ok(Value::Array(manifest))
}
async fn capture(icon: &ToolIcon) -> Result<(Vec<u8>, String)> {
    if let Some(data) = icon.src.strip_prefix("data:") {
        let (header, body) = data
            .split_once(',')
            .ok_or_else(|| anyhow::anyhow!("invalid icon data URI"))?;
        let mime = header.split(';').next().unwrap_or("image/png").to_owned();
        let bytes = if header.ends_with(";base64") {
            base64::engine::general_purpose::STANDARD.decode(body)?
        } else {
            let mut result = vec![];
            let mut bytes = body.bytes();
            while let Some(b) = bytes.next() {
                if b == b'%' {
                    let a = bytes.next().ok_or_else(|| anyhow::anyhow!("bad escape"))?;
                    let b = bytes.next().ok_or_else(|| anyhow::anyhow!("bad escape"))?;
                    result.push(u8::from_str_radix(std::str::from_utf8(&[a, b])?, 16)?);
                } else {
                    result.push(b);
                }
            }
            result
        };
        ensure!(
            mime.starts_with("image/") && bytes.len() <= 512 * 1024,
            "invalid icon media"
        );
        return Ok((bytes, mime));
    }
    let url = url::Url::parse(&icon.src)?;
    ensure!(
        matches!(url.scheme(), "https" | "http"),
        "unsupported icon source"
    );
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(250))
        .build()?;
    let response = client.get(url).send().await?.error_for_status()?;
    let mime = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("image/png")
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    ensure!(mime.starts_with("image/"), "icon is not image media");
    ensure!(
        response.content_length().unwrap_or(0) <= 512 * 1024,
        "icon is too large"
    );
    use futures_util::StreamExt;
    let mut stream = response.bytes_stream();
    let mut bytes = vec![];
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        ensure!(bytes.len() + chunk.len() <= 512 * 1024, "icon is too large");
        bytes.extend_from_slice(&chunk);
    }
    Ok((bytes, mime))
}
pub async fn for_message_on(
    connection: &mut sqlx::SqliteConnection,
    session: &str,
    message: &str,
) -> Result<std::collections::HashMap<i64, ToolPresentation>> {
    let rows=sqlx::query("SELECT c.content_index,s.* FROM call_index c JOIN request_tools r ON r.request_id=c.request_id AND r.wire_name=c.wire_name JOIN tool_snapshots s ON s.hash=r.snapshot_hash WHERE c.message_id=?").bind(message).fetch_all(&mut *connection).await?;
    let mut result = std::collections::HashMap::new();
    for row in rows {
        let hash: String = row.get("hash");
        let icons = sqlx::query("SELECT * FROM tool_icons WHERE snapshot_hash=? ORDER BY position")
            .bind(&hash)
            .fetch_all(&mut *connection)
            .await?
            .into_iter()
            .map(|icon| ToolIcon {
                src: format!(
                    "/api/sessions/{session}/files/{}",
                    icon.get::<String, _>("blob_hash")
                ),
                mime_type: Some(icon.get("mime_type")),
                sizes: icon
                    .get::<Option<String>, _>("sizes_json")
                    .and_then(|v| serde_json::from_str(&v).ok()),
                theme: match icon.get::<Option<String>, _>("theme").as_deref() {
                    Some("dark") => Some(ToolIconTheme::Dark),
                    Some("light") => Some(ToolIconTheme::Light),
                    _ => None,
                },
            })
            .collect();
        let index: i64 = row.get("content_index");
        let execution_revision:i64=sqlx::query_scalar("SELECT COALESCE(MAX(t.commit_seq),0) FROM work_call_index w JOIN tool_invocations t ON t.invocation_id=w.work_id WHERE w.call_message_id=? AND w.call_content_index=?").bind(message).bind(index).fetch_one(&mut *connection).await?;
        result.insert(
            index,
            ToolPresentation {
                execution_revision,
                snapshot_id: hash,
                display_name: row.get("display_name"),
                emoji: row.get("emoji"),
                icons,
            },
        );
    }
    Ok(result)
}
