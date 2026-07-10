use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelDefault {
    pub main: Option<String>,
    pub recovery: Option<String>,
    pub subagent: Option<String>,
}
