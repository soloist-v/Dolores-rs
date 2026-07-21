mod conversation;
mod mcp;
mod model;
mod rule;
mod session;
mod session_rule;
mod tool;
mod user;
mod workspace;

pub use conversation::{
    AssistantContentType, ConversationData, ConversationMediaData, MessageType, UserContentType,
};
pub use conversation::{MESSAGE_MEDIA_SCHEMA_SQL, MESSAGE_MEDIA_TABLE_NAME};
pub use conversation::{MESSAGES_SCHEMA_SQL, MESSAGES_TABLE_NAME};
pub use mcp::{McpServerData, McpServerTransport, McpToolExposeMode};
pub use model::{ModelData, ProviderData};
pub use rule::RuleData;
pub use session::{AgentKind, SessionData, SessionStatus};
pub(crate) use session_rule::{SessionMcpServerRuleData, SessionRuleEffect, SessionToolRuleData};
pub(crate) use session_rule::{row_to_mcp_server_rule, row_to_tool_rule, validate_session_rule};
use std::borrow::Borrow;
use std::fmt::Display;
pub use tool::{
    CURRENT_TOOL_MANIFEST_VERSION, CommandToolCfg, InstalledTool, OutputAdapterCfg,
    TOOL_MANIFEST_FILE, ToolManifest, ToolRegistration, ToolSpecCfg,
};
pub use user::UserInputPendingData;
pub use workspace::WorkspaceKind;

// Row-decoding helpers are private to each model's schema, but the extra
// lookup helpers that live in `database::crud` need them to build values
// from query results without duplicating the row-mapping logic.
pub use conversation::rows_to_conversation_data;
pub use mcp::row_to_mcp_server;
pub use model::row_to_model;
pub use session::row_to_session;
pub use user::row_to_user_input_pending;

use sqlx::SqlitePool;

pub trait Table: Sized {
    type PrimaryKey: Send + 'static;
    fn table_name() -> &'static str;
    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()>;
    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey>;
    async fn find_by_id<Q>(pool: &SqlitePool, id: &Q) -> anyhow::Result<Self>
    where
        Self::PrimaryKey: Borrow<Q>,
        Q: ?Sized + Sync + Display,
        for<'q> &'q Q: sqlx::Encode<'q, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite>;
    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()>;
}

/// Initialize the global catalog schema in `data.sqlite`.
pub async fn create_data_home_schema(pool: &SqlitePool) -> anyhow::Result<()> {
    SessionData::create_schema(pool).await?;
    SessionMcpServerRuleData::create_schema(pool).await?;
    SessionToolRuleData::create_schema(pool).await?;
    ProviderData::create_schema(pool).await?;
    ModelData::create_schema(pool).await?;
    McpServerData::create_schema(pool).await?;
    RuleData::create_schema(pool).await?;
    UserInputPendingData::create_schema(pool).await?;
    ToolRegistration::create_schema(pool).await?;
    Ok(())
}

/// Initialize the per-agent conversation schema in `session.sqlite`.
pub async fn create_agent_schema(pool: &SqlitePool) -> anyhow::Result<()> {
    ConversationData::create_schema(pool).await?;
    ConversationMediaData::create_schema(pool).await
}
