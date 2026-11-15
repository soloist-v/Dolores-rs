mod agent_input;
mod agent_plan;
mod conversation;
mod mcp;
mod model;
mod project;
mod protocol_upgrade;
mod rule;
mod session;
mod session_rule;
mod tool_catalog;
mod tool_directory;
mod tool_invocation;
mod user;
mod workspace;

pub use conversation::{ConversationData, MessageType};
pub use conversation::{MESSAGES_TABLE_NAME, messages_schema_sql};
pub use mcp::{
    CURRENT_MCP_SERVER_MANIFEST_VERSION, CommandInputAdapterCfg, CommandServerCfg,
    CommandSubcommandCfg, InstalledMcpServer, MCP_SERVER_MANIFEST_FILE, McpClientPolicy,
    McpServerCredential, McpServerManifest, McpServerRegistration, McpServerSource, McpServerSpec,
    OutputAdapterCfg, SseMcpCfg, StdioMcpCfg, StreamableHttpMcpCfg,
};
pub use model::{ModelData, ProviderData};
pub use project::{DEFAULT_PROJECT_ID, DEFAULT_PROJECT_NAME, ProjectData};
pub use rule::RuleData;
pub use session::{AgentKind, SessionData, SessionStatus};
pub(crate) use session_rule::{SessionMcpServerRuleData, SessionRuleEffect};
pub(crate) use session_rule::{row_to_mcp_server_rule, validate_session_rule};
use std::borrow::Borrow;
use std::fmt::Display;
pub(crate) use tool_catalog::row_to_tool_catalog;
pub use tool_catalog::{TOOL_CATALOG_TABLE_NAME, ToolCatalogData};
pub use tool_directory::{
    GlobalToolCatalogData, McpServerCatalogData, create_tool_directory_schema,
};
pub use tool_invocation::ToolInvocationData;
pub use user::UserInputPendingData;
pub use workspace::WorkspaceKind;

// Row-decoding helpers are private to each model's schema, but the extra
// lookup helpers that live in `database::crud` need them to build values
// from query results without duplicating the row-mapping logic.
pub(crate) use agent_input::row_to_agent_input_request;
pub(crate) use agent_plan::row_to_agent_plan;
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
    sqlx::query("CREATE TABLE IF NOT EXISTS conversation_projection(session_id TEXT PRIMARY KEY,generation TEXT NOT NULL,commit_seq INTEGER NOT NULL)").execute(pool).await?;
    ProjectData::create_schema(pool).await?;
    SessionData::create_schema(pool).await?;
    SessionMcpServerRuleData::create_schema(pool).await?;
    ProviderData::create_schema(pool).await?;
    ModelData::create_schema(pool).await?;
    protocol_upgrade::apply(pool).await?;
    McpServerRegistration::create_schema(pool).await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS mcp_credentials (
            id TEXT PRIMARY KEY,
            bearer_token TEXT NOT NULL
        )
        "#,
    )
    .execute(pool)
    .await?;
    RuleData::create_schema(pool).await?;
    UserInputPendingData::create_schema(pool).await?;
    create_tool_directory_schema(pool).await?;
    crate::installers::store::create_schema(pool).await?;
    // Storage formats are not stable yet. The unified MCP catalog replaces
    // legacy configured tools without a compatibility or data migration path.
    sqlx::query("DROP TABLE IF EXISTS tools")
        .execute(pool)
        .await?;
    sqlx::query("DROP TABLE IF EXISTS session_tool_rules")
        .execute(pool)
        .await?;
    Ok(())
}

/// Initialize the per-agent conversation product relations in `conversation.db`.
pub async fn create_agent_schema(pool: &SqlitePool) -> anyhow::Result<()> {
    anyhow::ensure!(
        crate::storage::conversation::schema::version(pool).await?
            == crate::storage::conversation::schema::VERSION,
        "conversation schema must be initialized explicitly"
    );
    AgentInputRequestData::create_schema(pool).await?;
    AgentPlanData::create_schema(pool).await?;
    ToolCatalogData::create_schema(pool).await
}
pub use agent_input::{
    AGENT_INPUT_REQUEST_TABLE_NAME, AgentInputOption, AgentInputQuestion, AgentInputRequestData,
    AgentInputRequestStatus,
};
pub use agent_plan::{AgentPlanData, AgentPlanItem, AgentPlanItemStatus};
