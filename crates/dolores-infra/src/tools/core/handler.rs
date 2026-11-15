use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolOrigin {
    BuiltIn {
        tool_name: String,
    },
    Mcp {
        server_id: String,
        remote_tool_name: String,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolIconTheme {
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolExecutionMode {
    Concurrent,
    Barrier,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ToolIcon {
    pub src: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sizes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<ToolIconTheme>,
}

/// 发送给 LLM 的函数调用描述。
///
/// 该结构将工具的稳定名称、面向模型的说明和参数 schema 聚合在一起，以便序列化到
/// provider 请求或持久化配置中。`Clone` 允许注册表和请求构建过程独立持有同一份描述。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolSchema {
    /// 工具的规范名称，应与 [`crate::tools::Tool::name`] 一致。
    pub name: String,
    /// 面向模型的自然语言说明，应明确工具的能力、输入语义和重要限制。
    pub description: String,
    /// 描述调用参数的 JSON Schema，通常为对象 schema。
    pub parameters: serde_json::Value,
    /// 是否要求模型严格遵守 `parameters` schema。
    ///
    /// 当值为 `None` 时，序列化结果会省略此字段，表示调用方没有指定严格模式策略，而非
    /// 显式请求 `false`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
}

/// 工具调用可能产生的副作用等级。
///
/// 此枚举用于向上层暴露风险和调度线索，而不是替代具体工具的授权、路径校验或用户确认。
/// 即使标记为 `Read`，工具仍必须自行保证它确实不会修改持久状态。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SideEffect {
    /// 只读取本地或已允许的数据，不修改持久状态。
    Read,
    /// 写入或更新本地持久状态；这是未显式分类工具的保守默认值。
    #[default]
    Write,
    /// 访问外部网络或远程服务。远端操作是否会修改数据需由具体工具和策略另行判断。
    Network,
    /// 删除数据、覆盖不可恢复内容或执行其他高风险、难以撤销的操作。
    Destructive,
}
