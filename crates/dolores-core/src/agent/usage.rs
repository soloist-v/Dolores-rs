use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct UsageProfile {
    pub max_context_tokens: Option<usize>,
    pub max_completion_tokens: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Usage {
    #[serde(flatten)]
    pub usage: rig_core::completion::Usage,
    pub profile: UsageProfile,
}
