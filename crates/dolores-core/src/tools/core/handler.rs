use crate::model::{ApiProtocol, ModelCapabilities};
use crate::tools::core::error::ToolError;
use crate::tools::{ToolHandlerOutput, ToolInvocationContext};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::LazyLock;
use std::time::Duration;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// 所有工具实现必须遵守的统一执行契约。
///
/// 调度层需要把文件、网络、终端等异构工具统一保存为
/// `dyn ToolHandler`，并在不同任务之间按需分派。因此 trait 同时要求：
///
/// - `Send + Sync`：工具实例可以安全地被多线程异步运行时共享；
/// - `'static`：注册后的工具不能借用短生命周期的局部数据；
/// - 异步 `execute`：工具调用通常包含文件 I/O、HTTP 或子进程等待，不应阻塞执行器线程。
///
/// 这里使用 `async_trait`，而不是直接声明原生异步 trait 方法，是为了让
/// `ToolHandler` 可以作为 trait object 动态分发。宏会把异步方法转换为可装箱的
/// future；这带来的少量分配和动态分发开销，相比实际工具 I/O 的等待时间可以忽略。
#[async_trait]
pub trait ToolHandler: Send + Sync + 'static {
    /// 返回工具的规范且唯一名称，例如 `read_file` 或 `terminal`。
    ///
    /// 该名称是调度、配置引用和向模型暴露 schema 时使用的主标识；实现应返回稳定的
    /// 稳定名称；MCP 等动态工具可以返回实例持有的运行时名称。
    fn name(&self) -> &str;

    fn origin(&self) -> ToolOrigin {
        ToolOrigin::BuiltIn {
            tool_name: self.name().to_string(),
        }
    }

    fn icons(&self) -> Option<&[ToolIcon]> {
        None
    }

    /// 返回调度器仍应接受的历史名称，用于向后兼容重命名后的工具。
    ///
    /// 别名只用于入站调用解析，不会出现在发送给 LLM 的工具 schema 列表中；模型始终
    /// 应看到 [`Self::name`] 返回的规范名称。默认返回空切片，表示不存在历史名称。
    fn aliases(&self) -> &'static [&'static str] {
        &[]
    }

    /// 返回工具所属的工具集，例如 `file` 或 `web`。
    ///
    /// 工具集是启用/禁用和分组展示的最小粒度；它不是权限判断本身，因此工具实现仍应在
    /// 执行时遵守各自的工作区、网络或用户确认约束。
    fn toolset(&self) -> &'static str;

    /// 构造发送给 LLM 的 OpenAI 函数调用 schema。
    ///
    /// `description` 应说明工具意图和限制，`parameters` 应提供可由模型生成调用参数的
    /// JSON Schema。调度器据此让模型发现工具，但不会替代工具实现自身的参数校验。
    fn schema(&self) -> ToolSchema;

    /// 使用模型提供的 JSON 参数执行一次工具调用。
    ///
    /// `args` 已是可解析的 JSON 值，但字段存在性、类型组合以及业务范围仍由具体工具
    /// 负责验证。`ctx` 带有本次调用的 agent、tool call、run、工作目录和私有目录等
    /// 调用作用域信息。成功时返回写入工具结果的文本；失败时返回 `ToolError`，由上层
    /// 统一记录并转换为模型可见的调用错误。
    async fn execute(
        &self,
        args: serde_json::Value,
        ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError>;

    /// 在注册表构建阶段检查工具是否可用。
    ///
    /// 典型检查包括依赖二进制是否存在、必需环境变量是否已配置。该方法通常只调用一次，
    /// 因此应保持快速、无副作用，避免在这里发起网络请求或启动长期子进程。默认 `true`
    /// 让不依赖外部条件的简单工具无需额外实现。
    fn is_available(&self) -> bool {
        true
    }

    /// 声明此工具能否与其他同样允许并发的工具同时执行。
    ///
    /// 只有工具没有共享可变状态、没有顺序依赖，且并发调用不会彼此破坏结果时才应返回
    /// `true`。默认 `false` 采用保守策略，避免旧工具在尚未审计并发安全性时被错误并行。
    /// 若工具的冲突仅取决于目标文件路径，可通过 [`Self::path_arguments`] 提供更细粒度的
    /// 调度信息。
    fn parallel_safe(&self) -> bool {
        false
    }

    /// 返回工具的粗粒度副作用分类，供调度、策略和审计层使用。
    ///
    /// 该分类与“是否可并发”是两个独立维度：一个网络调用可能可重试却不适合并发，也可能
    /// 不修改本地文件但仍需要外部访问控制。默认值为 [`SideEffect::Write`]，要求工具只有
    /// 在明确审计为只读后才主动标记为 `Read`，从而避免将既有工具误判为无副作用。
    fn side_effect(&self) -> SideEffect {
        SideEffect::Write
    }

    /// 声明以相同参数重复调用时，是否预期具有幂等语义。
    ///
    /// 此信息可供超时或临时错误后的重试策略使用。幂等只表示重复调用不会产生额外可见
    /// 副作用，不表示调用一定无副作用，也不自动表示可安全并发。默认 `false`，避免对
    /// 发送消息、创建资源或递增计数等操作进行不安全重试。
    fn idempotent(&self) -> bool {
        false
    }

    /// 返回可选的工具专属执行时限。
    ///
    /// 返回 `Some(duration)` 时，该工具覆盖调度器的统一默认超时；返回 `None` 时使用
    /// 调度器配置的默认值。专属时限适合已知需要较长运行时间的工具，但不应借此绕过
    /// 全局取消和资源限制机制。
    fn timeout(&self) -> Option<Duration> {
        None
    }

    fn execution_mode(&self) -> ToolExecutionMode {
        ToolExecutionMode::Concurrent
    }

    /// 返回参数 JSON 中承载文件路径的字段名，用于并发调度时检测路径重叠。
    ///
    /// 调度器会根据这些字段从参数中提取目标路径，并阻止可能访问同一路径的调用同时运行。
    /// 因而即使 [`Self::parallel_safe`] 为 `false`，声明了路径参数的工具仍可在确认目标
    /// 路径互不冲突时获得更细粒度的并行机会。默认空切片表示调度器无法依据路径进一步
    /// 判断冲突，应继续采用保守的串行策略。
    fn path_arguments(&self) -> &'static [&'static str] {
        &[]
    }

    /// 返回用于 TUI 展示的图标。
    ///
    /// 该值仅影响呈现，不参与工具名称解析、schema 生成或执行策略；默认闪电图标表示
    /// 通用工具。
    fn emoji(&self) -> &'static str {
        "⚡"
    }

    fn required_model_capabilities(&self) -> &ModelCapabilities {
        static DEFAULT: LazyLock<ModelCapabilities> = LazyLock::new(ModelCapabilities::default);
        &DEFAULT
    }
    #[allow(unused)]
    fn supports_api_protocol(&self, protocol: ApiProtocol) -> bool {
        true
    }
}

/// 发送给 LLM 的函数调用描述。
///
/// 该结构将工具的稳定名称、面向模型的说明和参数 schema 聚合在一起，以便序列化到
/// provider 请求或持久化配置中。`Clone` 允许注册表和请求构建过程独立持有同一份描述。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolSchema {
    /// 工具的规范名称，应与 [`ToolHandler::name`] 一致。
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
