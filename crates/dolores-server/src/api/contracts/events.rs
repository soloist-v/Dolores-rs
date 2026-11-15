use super::*;

/// Renderer-facing entity categories for the `sidecar://data-changed`
/// event. Lives on the sidecar side because it's a wire-protocol
/// concern, not a core concept.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::api) enum DataEntityKind {
    Settings,
    AgentDirectory,
    AgentActivity,
    FileChanges,
    SessionList,
    Session,
    Timeline,
    StreamChunk,
    AgentInput,
    AgentPlan,
    ToolDirectory,
    ToolRuntime,
    ToolInvocation,
    Installation,
    Browser,
}
