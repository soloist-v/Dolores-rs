use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DataChangedEvent {
    Settings,
    FileChanges {
        session_id: String,
        run_id: String,
    },
    AgentDirectory {
        scope_id: String,
    },
    AgentActivity {
        session_id: String,
    },
    ConversationCommitted {
        session_id: String,
        generation: String,
        commit_seq: i64,
    },
    Browser {
        root_session_id: String,
    },
    Installation {
        id: Option<String>,
    },
    ToolRuntime {
        runtime_id: String,
        scope_id: Option<String>,
        revision: u64,
    },
    ToolInvocation {
        session_id: String,
        run_id: String,
        invocation_id: String,
    },
    Session {
        id: String,
    },
    ConversationDelta {
        session_id: String,
    },
    StreamCacheCleaned {
        session_id: String,
    },
    ToolDirectory {
        server_id: String,
        generation: i64,
    },
    AgentInputRequest {
        session_id: String,
        request_id: String,
    },
    AgentPlan {
        session_id: String,
        run_id: String,
        version: i64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum McpStateChangedEvent {
    Connecting {
        session_id: String,
        name: String,
    },
    Connected {
        session_id: String,
        name: String,
    },
    ConnectError {
        session_id: String,
        name: String,
        error: String,
    },
    FetchingTools {
        session_id: String,
        name: String,
    },
    FetchToolsError {
        session_id: String,
        name: String,
        error: String,
    },
    FetchedTools {
        session_id: String,
        name: String,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ContextRecoveryEvent {
    Start { session_id: String },
    Progress { session_id: String, message: String },
    End { session_id: String },
}
