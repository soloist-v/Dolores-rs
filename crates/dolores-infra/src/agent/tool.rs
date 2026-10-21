use crate::tools::ToolOutput;
use rig_core::message::ToolCall;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolExecution {
    pub tool_call: ToolCall,
    pub invocation_id: String,
    pub request_id: String,
    #[serde(default)]
    pub runtime: Option<crate::tools::runtime::WorkSnapshot>,
    pub output: ToolOutput,
    pub ok: bool,
}
