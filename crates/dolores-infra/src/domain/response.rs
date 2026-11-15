use crate::database::model::{ConversationData, RuleData, SessionData};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct CoreSessionSummary {
    pub session: SessionData,
    pub agent_live_status: AgentLiveStatus,
}

pub struct SendInputResult {
    pub session: CoreSessionSummary,
    pub sessions: Vec<CoreSessionSummary>,
}

pub struct OpenWorkspaceResult {
    pub session: CoreSessionSummary,
    pub sessions: Vec<CoreSessionSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentLiveStatus {
    Alive,
    Dead,
}

impl AgentLiveStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Alive => "alive",
            Self::Dead => "dead",
        }
    }
}

#[derive(Debug, serde::Serialize)]
pub struct QueryConversationResp {
    pub run: Option<crate::storage::conversation::run::ConversationRun>,
    #[serde(skip)]
    pub tool_results: std::collections::HashMap<(i64, usize), ConversationData>,
    pub snapshot: crate::storage::conversation::reader::ConversationSnapshot,
    /// 当前页的消息列表
    pub items: Vec<ConversationData>,
    /// 分页元数据
    pub pagination: CursorPaginationMeta<String>,
}

#[derive(Debug, serde::Serialize)]
pub struct CursorPaginationMeta<T> {
    /// 下一次查询时应当传入的 cursor
    /// 如果为 None，说明已经没有更多数据了
    pub next_cursor: Option<T>,
    /// 当前页实际返回的条数
    pub count: usize,
    /// 是否还有下一页
    pub has_more: bool,
}

#[derive(serde::Serialize)]
pub struct QueryRuleResp {
    /// 当前页的消息列表
    pub items: Vec<RuleData>,
    /// 分页元数据
    pub pagination: CursorPaginationMeta<i64>,
}
