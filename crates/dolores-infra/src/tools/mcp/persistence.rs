//! Explicit promotion is the only path from an Agent draft to global settings.
use super::definition::ServerDefinition;
use crate::{database::model::McpServerManifest, tools::discovery::GlobalToolCatalogStore};
use anyhow::{Result, ensure};
use sqlx::SqlitePool;
use std::sync::atomic::Ordering;

pub(crate) async fn persist(pool: &SqlitePool, definition: &ServerDefinition) -> Result<()> {
    let mut evidence = definition.verified.lock().clone();
    if evidence.is_empty() && definition.saved() {
        let previous: Option<String> = sqlx::query_scalar(
            "SELECT evidence_json FROM mcp_verifications WHERE server_id=? AND revision=?",
        )
        .bind(&definition.installed.registration.id)
        .bind(&definition.revision)
        .fetch_optional(pool)
        .await?;
        if let Some(previous) = previous {
            evidence = serde_json::from_str(&previous)?;
            *definition.verified.lock() = evidence.clone();
        }
    }
    ensure!(
        !evidence.is_empty(),
        "MCP has not been tested: invoke one of its tools or read a resource successfully before persist"
    );
    let installed = &definition.installed;
    let registration = &installed.registration;
    let home = registration.resolve_home_dir(
        &definition.context.data_home,
        &definition.context.mcp_servers_dir,
    )?;
    let mut tx = pool.begin().await?;
    // Acquire the SQLite writer before checking the durable identity.
    sqlx::query("UPDATE mcp_servers SET enabled=enabled WHERE id=?")
        .bind(&registration.id)
        .execute(&mut *tx)
        .await?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM mcp_servers WHERE id=?)")
        .bind(&registration.id)
        .fetch_one(&mut *tx)
        .await?;
    if exists {
        // Reading through the same transaction avoids an accidental upsert over
        // another root's configuration. A matching retry only refreshes evidence.
        let row: (String,bool,String,String,String,String,String) = sqlx::query_as("SELECT home_dir,enabled,allowed_agent_kinds_json,tools_include_json,tools_exclude_json,source,client_policy_json FROM mcp_servers WHERE id=?")
            .bind(&registration.id).fetch_one(&mut *tx).await?;
        ensure!(
            row.0 == registration.home_dir
                && row.1 == registration.enabled
                && serde_json::from_str::<
                    std::collections::BTreeSet<crate::database::model::AgentKind>,
                >(&row.2)?
                    == registration.allowed_agent_kinds
                && serde_json::from_str::<Vec<String>>(&row.3)? == registration.tools_include
                && serde_json::from_str::<Vec<String>>(&row.4)? == registration.tools_exclude
                && row.5 == registration.source.as_str()
                && serde_json::from_str::<crate::database::model::McpClientPolicy>(&row.6)?
                    == registration.client,
            "MCP id conflict: a different configuration is already saved as {}",
            registration.id
        );
        ensure!(
            McpServerManifest::load(&home).await? == installed.manifest,
            "MCP manifest changed since testing; register and test its new revision"
        );
    } else {
        installed.manifest.write(&home).await?;
        tokio::fs::OpenOptions::new()
            .write(true)
            .open(home.join(crate::database::model::MCP_SERVER_MANIFEST_FILE))
            .await?
            .sync_all()
            .await?;
        crate::storage::conversation::files::sync_directory(&home)?;
        sqlx::query("INSERT INTO mcp_servers(id,home_dir,enabled,allowed_agent_kinds_json,tools_include_json,tools_exclude_json,source,client_policy_json) VALUES(?,?,?,?,?,?,?,?)")
            .bind(&registration.id).bind(&registration.home_dir).bind(registration.enabled)
            .bind(serde_json::to_string(&registration.allowed_agent_kinds)?).bind(serde_json::to_string(&registration.tools_include)?)
            .bind(serde_json::to_string(&registration.tools_exclude)?).bind(registration.source.as_str()).bind(serde_json::to_string(&registration.client)?)
            .execute(&mut *tx).await?;
    }
    sqlx::query("INSERT INTO mcp_verifications(server_id,revision,evidence_json,verified_at) VALUES(?,?,?,?) ON CONFLICT(server_id) DO UPDATE SET revision=excluded.revision,evidence_json=excluded.evidence_json,verified_at=excluded.verified_at")
        .bind(&registration.id).bind(&definition.revision).bind(serde_json::to_string(&evidence)?).bind(chrono::Utc::now().to_rfc3339()).execute(&mut *tx).await?;
    // A commit whose acknowledgement is lost may already be durable. Retaining
    // an orphan directory is safe; deleting a committed manifest is not.
    if let Some(home) = &definition.home {
        home.retained.store(true, Ordering::Release);
    }
    tx.commit().await?;
    definition.persisted.store(true, Ordering::Release);
    let catalog = GlobalToolCatalogStore::new(pool.clone());
    let tools = definition.catalog.lock().clone();
    if let Some(tools) = tools
        && let Some(generation) = catalog.replace_server_tools(installed, &tools).await?
    {
        crate::events::notify::service_notify(
            crate::events::notify::ServiceNotification::tool_directory_changed(
                &registration.id,
                generation,
            ),
        );
    }
    crate::events::notify::service_notify(crate::events::notify::ServiceNotification::DataChanged(
        crate::events::event::DataChangedEvent::Settings,
    ));
    Ok(())
}
