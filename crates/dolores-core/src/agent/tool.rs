use crate::tools::ToolHandlerOutput;
use rig_core::completion::Message;
use rig_core::message::{ToolCall, ToolResultContent};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ToolExecution {
    pub(crate) tool_call: ToolCall,
    pub(crate) output: ToolHandlerOutput,
    pub(crate) ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) enum ToolExecutionOutput {
    Content(ToolResultContent),
    ContentWithSyntheticUserMessages {
        text: ToolResultContent,
        #[serde(skip)]
        messages: Vec<Message>,
    },
}

impl ToolExecutionOutput {
    pub(crate) fn tool_result_text(&self) -> &ToolResultContent {
        match self {
            Self::Content(text) => text,
            Self::ContentWithSyntheticUserMessages { text, .. } => text,
        }
    }

    pub(crate) fn synthetic_user_messages(&self) -> &[Message] {
        match self {
            Self::Content(_) => &[],
            Self::ContentWithSyntheticUserMessages { messages, .. } => messages,
        }
    }
}
