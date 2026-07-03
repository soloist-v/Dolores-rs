mod conversation;
mod mcp;
mod model;
mod session;
mod workspace;

pub use conversation::{AssistantContentType, ConversationData, MessageType, UserContentType};
pub use mcp::{McpServerData, McpServerTransport, McpToolExposeMode};
pub use model::{ModelData, ProviderData};
pub use session::{SessionData, SessionStatus};
pub use workspace::WorkspaceKind;

// Row-decoding helpers are private to each model's schema, but the extra
// lookup helpers that live in `database::crud` need them to build values
// from query results without duplicating the row-mapping logic.
pub(crate) use conversation::row_to_conversation_data;
pub(crate) use mcp::row_to_mcp_server;

use sqlx::SqlitePool;

pub trait Table: Sized {
    type PrimaryKey: Send + 'static;
    fn table_name() -> &'static str;
    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()>;
    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey>;
    async fn find_by_id(id: Self::PrimaryKey, pool: &SqlitePool) -> anyhow::Result<Self>;
    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()>;
}

/// Initialize the global catalog schema in `data.sqlite`.
pub async fn create_data_home_schema(pool: &SqlitePool) -> anyhow::Result<()> {
    SessionData::create_schema(pool).await?;
    ProviderData::create_schema(pool).await?;
    ModelData::create_schema(pool).await?;
    McpServerData::create_schema(pool).await?;
    Ok(())
}

/// Initialize the per-agent conversation schema in `session.sqlite`.
pub async fn create_agent_schema(pool: &SqlitePool) -> anyhow::Result<()> {
    ConversationData::create_schema(pool).await
}
