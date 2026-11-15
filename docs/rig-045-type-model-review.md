# Rig 0.45 更新后的语义与类型模型复审

日期：2026-10-21。

下述被复审的产品实现已随整体重构迁入 `dolores-infra`，源码链接指向现位置；新 core 的实现与生产切换状态见 [实施记录](dolores-target-implementation.md)。

后续整体重构以 [Dolores 目标架构](dolores-target-architecture.md) 为主方案；本文保留 SDK 源码依据和反例证据，目标类型发生冲突时以主方案为准。

状态：已完成源码复审及八项可执行语义探针；本文的目标类型尚未替换生产实现。本文修订 [统一工具运行时设计](unified-tool-runtime-design.md) 中与模型交互、消息、结果和协议绑定有关的边界，不把首版通过回归等同于新语义已经完整实现。

## 1. 评审依据与结论

当前工作区使用 `rig-core 0.45.0`。已安装包的 `.cargo_vcs_info.json` 指向上游提交 `98ed06d7f1c911e6e4c7fdb5d690093bc964c514`，对应发布源码位于 `crates/rig-core`。以下 API 名称以该源码为准；迁移说明和历史 PR 用于理解动机。历史 PR 中的 `transcript` 等中间名称不能直接当作当前 API，当前调用配对入口是 `conversation::pairing`。

这次更新值得重新设计的原因，是上游修正了“模型响应等于一段 assistant 文本及若干函数调用”的假设。消息已经是具有顺序、来源和回放条件的内容项；预览片段、模型响应、可执行调用、工具结果、一次网络尝试和用户请求的完成状态各有不同语义。

目标是让这些差异进入构造边界，同时删去 SDK 已经拥有的重复模型。四个工具运行时原语仍能表达对象身份与资源所有权，但这不证明目前围绕它们的 `CompletionInput`、`ToolOutput`、`ToolExecution`、`ClientContract` 和模型配置合理。

## 2. 上游变化解决了什么问题

| 变化 | 解决的问题 | 对 Dolores 的要求 |
| --- | --- | --- |
| `AssistantMessage { content, origin, stop }`，内容项各自携带 native 信息或成为 `Opaque` | 一次响应可能混有 reasoning、文本、服务端工具和客户端工具；把整个回合压成一个 ID 或字符串会丢失回放条件 | 模型边界直接使用 SDK 消息，保留内容顺序、来源与停止状态 |
| 流事件以 `Part` 表示片段，`End` 给出定稿内容；`Streamed::partial()` 提供 SDK 折叠的部分响应 | 参数片段和文本预览不等于可以提交到历史的完整内容，调用 ID 也不一定在开始时就可用 | UI 预览按片段组织，终态使用 SDK 的完整或部分响应，不另写第二个模型响应折叠器 |
| `ToolFunction` 同时保留参数对象与 `invalid_arguments`，响应另有 `unfinished_calls()` | 可以为展示容错解析坏 JSON，同时阻止它悄悄变成真实操作 | 调用可展示、参数可解析、调用可执行分别判断 |
| `CallId` 区分 provider ID 和本地补发 ID，配对按出现次数处理 | 无 ID 与真 ID 不同；重复 ID 也不能被集合去重 | 保留 typed ID；业务调用以本地身份关联，不能只以 wire ID 唯一定位 |
| 结构化 `ToolOutput`、`ToolResult`、工具执行错误及 provider 错误报告 | 文本、JSON、多模态、拒绝和失败有不同语义，字符串不能承载重试与诊断规则 | 复用已有结果类型，在最后的显示边界才渲染文本 |
| `ModelSpec` / `ModelFacts`、`GenerationOptions`、`ProviderOptions` | 模型能力、用户请求选项和 provider 特有参数不是同一件事 | 分离事实、偏好和请求策略；让 planner 与 SDK encoder 使用同一份有效模型事实 |
| `Conversation`、消息身份、变更记录和 `TurnRecord` | 运行、持久化、编辑与恢复应使用一致的消息及配对语义 | 先评估直接采用这些能力，不能继续围绕旧 `prompt + history` 新建一套会话模型 |

动机依据：[有序内容与来源重构](https://github.com/0xPlaygrounds/rig/pull/2713)、[调用配对与可恢复运行](https://github.com/0xPlaygrounds/rig/pull/2762)、[结构化工具错误](https://github.com/0xPlaygrounds/rig/pull/2687)、[模型选项与事实](https://github.com/0xPlaygrounds/rig/pull/2750)、[模型事实进入编码器](https://github.com/0xPlaygrounds/rig/pull/2769)、[统一流式与非流式折叠](https://github.com/0xPlaygrounds/rig/pull/2681)。

上述变化不自动证明 SDK 的全部默认策略适合 Dolores。例如，SDK 的来源匹配不包含 Dolores 的账户隔离边界，通用 agent 也不拥有本项目要求的持久工具实例和根树关闭责任。复用适合的语义，并明确补足产品约束，不能把整个上游运行时照搬进来。

## 3. 当前代码中的具体反例

| 位置 | 已核实的现状 | 需要改变的边界 |
| --- | --- | --- |
| [执行器](../crates/dolores-infra/src/agent/execution.rs) `execute_tool_call` | 直接将 `function.arguments` 克隆为对象并 dispatch，没有拒绝 `invalid_arguments` | 输入中 `{"path":"README.md"` 即使缺少末尾括号也可能得到有效 `path` 字段，参数反序列化不能替代完整性检查 |
| 同文件 `collect_rig_stream` | 出错或取消时从 `partial_text` 重建消息，已收到的事件另外存放 | 事件归档不等于 SDK 折叠出的消息；重建消息缺少已结束的其他内容项和原始来源，应使用 `partial()` |
| 同文件响应入库 | `response.message()` 为空时用 `AssistantMessage::new(choice)` 兜底 | 空响应应该记录为尝试事实或诊断，不能补造一个没有来源、没有停止状态的空 assistant 历史项 |
| [AgentContext](../crates/dolores-infra/src/context/mod.rs) | 维护 `history` 与可移动的 `prompt`；没有 prompt 时补造空 user；provider 续传另从 history 弹出尾项 | 真实的有序会话不应被这种拆分决定，assistant 尾部本身就是合法的 SDK 输入形状 |
| [现有 ToolOutput](../crates/dolores-infra/src/tools/core/registry.rs) | `Json(Value)` 在 `result()` 中转为文本；上下文重置、合成消息混在输出变体里 | 直接使用 SDK 结构化输出，宿主控制动作作为独立结果附加信息 |
| [ToolExecution](../crates/dolores-infra/src/agent/tool.rs) | `output` 与 `ok` 独立保存；错误在执行边界转成字符串 | 结果分类应由互斥状态拥有，模型反馈和诊断从它派生；现状是可表示非法组合的设计问题，不表示已经观察到所有组合 |
| [模型配置](../crates/dolores-infra/src/model/mod.rs) | `ModelCapabilities` 同时存 modalities 与 Local/Native/Auto 搜索偏好；`supports` 只判断 modalities | 能力事实与用户选择使用不同类型，工具要求也不能复用带偏好的模型配置结构 |
| [ClientContract](../crates/dolores-infra/src/tools/tool.rs) 与 [plan](../crates/dolores-infra/src/tools/plan.rs) | 工具对象固定存 protocol、wire name 和 provider declaration；planner 判断具体声明版本 | 这与原设计“对象表达语义、adapter 选择编码”的目标有距离，应把协议版本判断移回 adapter |
| 同一模型调用路径 | 部分 provider/工具错误经 `to_string()` 穿过 agent 边界 | SDK 的错误分类、重试信息、request ID 和诊断不能只剩展示字符串 |
| [回放边界](../crates/dolores-infra/src/model/tools/replay.rs) | 从 `ext_data` 读取端点字符串，额外决定是否剥离 native 内容 | 保留额外端点隔离的目的，但用明确的回放范围定义它；SDK 的 API/provider/model/context 匹配继续由 SDK 处理 |

其中参数完整性、typed ID、结构化输出和有序会话的 SDK 行为，已通过 [八项语义探针](experiments/rig-045-semantics/README.md) 验证。流中断行为核对了发布源码及上游测试，尚未在本轮增加 Dolores 的 HTTP 回归；不能把探针通过描述为生产问题已修复。

## 4. 类型的归属：SDK 事实与 Dolores 决策

以下 SDK 类型直接用于 Rust 模型边界，不再手工制作逐字段镜像：

- `Message`、`AssistantMessage`、`AssistantContent`、`Origin`、`CallId`、`ToolName`。
- `CompletionRequest`、`CompletionResponse`、`Usage`、`GenerationOptions`、`ProviderOptions`。
- `rig_core::tool::ToolOutput`、`ToolResult`、`ToolExecutionError` 及 `ErrorReport`。
- `Conversation`、它的消息身份与变更、`TurnRecord` 和 `conversation::pairing`。

Dolores 自己拥有的语义仍然包括：

- 根工具对象、资源及租约、父子作用域、调用监督、准入、撤销和关闭责任。
- 会话/epoch/run 与实际调用的关联、请求预算、允许怎样续传或重试。
- 给定模型、能力视图和策略下的不可变请求绑定。
- 工具提出的上下文编辑及其应用记录。
- SQLite 提交、业务通知、展示 DTO，以及额外的回放隔离范围。

SDK 类型可以出现在 core 的 Rust 接口中。HTTP、WebSocket 和前端继续使用产品 DTO，持久化继续使用显式版本的 codec；两者均不直接承诺 SDK 的 serde 格式永久稳定。这些边界具有独立变化原因，与在 core 内复制 SDK 模型不同。

类型是否存在，用“拥有哪一项独立语义或排除哪一种非法状态”判断。普通配置、字段别名、每一个 JSON 变体不因此都需要 trait、newtype 或 adapter。

## 5. 一个会话序列，三种不同的完成单位

### 5.1 Conversation 是有序历史

`AgentContext` 改为组合 SDK `Conversation` 和 Dolores 的系统上下文、图像可见策略。删除独立的可移动 `prompt` 及其 promote/pop 规则。上下文重置、历史编辑和回退形成明确的会话变更。

模型请求读取不可变消息快照。图像可见性和额外回放范围只投影本次输入，不改写持久历史；有意的上下文压缩或编辑则写入会话变更，不能混用两种操作。

`CompletionRequest` 的构造器虽然仍有 prompt 便利参数，其实际存储是 `chat_history`。可以将真实尾项与前缀交给构造器，也可以在一个私有构造入口直接设置序列；这种局部构造细节不需要成为 Dolores 的历史类型。

### 5.2 用户运行、模型步骤、网络尝试分开

```text
一次用户运行 run
  -> 若干模型步骤 step
       -> 一次或多次网络尝试 attempt
       -> 零个或多个客户端工具调用 invocation
```

SDK `TurnRecord` 记录从发起消息到回答/停止/失败的用户回合，不把它当作每个模型请求的计数器。当前 `max_turns` 的模型循环限制应以“最多模型步骤”表达；一次重试也不能冒充一个新的用户回合。

请求计划的业务 ID、每次尝试的 invocation ID、SDK 的 response ID、provider HTTP request ID 分别保留。已有模型工作 invocation 与 attempt 一一对应时直接复用该身份，不另造一组内容相同的 UUID。

### 5.3 模型响应只折叠一次

SDK 负责从流事件得到 `CompletionResponse`。Dolores 根据同一事件产生 UI 预览；预览按 `(attempt, Part)` 更新，不能把不同片段合成一个不可区分的字符串。预览不是下一次模型输入。

尝试结束记录的形状可以是：

```rust,ignore
enum AttemptEnd {
    Received(CompletionResponse),
    Interrupted {
        partial: Option<CompletionResponse>,
        cause: AttemptFault,
    },
}
```

该片段是目标接口示意，未编译。`Received` 只说明 SDK 已交付响应，不表示模型成功回答；provider 拒绝和失败继续从响应读取。`Interrupted` 的 cause 说明宿主取消或传输失败，保留 typed provider 错误；不是第二份可独立修改的 `StopReason`。没有建立 SDK 流时允许没有 partial。

取消和错误后，在释放 stream 前取得 `partial()`，由 SDK 决定哪些内容已结束、哪些 native 内容不能安全保留。未定稿的参数或文本片段可以保留在诊断预览中，不能因此成为可执行调用或可回放的完整消息。空 choice 不补造 assistant。

一次 attempt 的终态、usage 和诊断提交一次。会话的 latest usage 是派生视图；重试、失败、拒绝与取消的统计从 attempt 记录派生，不从 raw JSON 再归一化或在两个回调中累计同一 usage。

## 6. 从响应到决策，再到可执行调用

### 6.1 响应事实不等于宿主下一步

保持 `CompletionResponse` 不可变，由纯判定函数结合运行策略与 adapter 的已验证语义产生下一步：完成、客户端批次、provider 续传、预算停止或失败。不要为了适配某个分支，修改原始响应的停止原因或全局接受未知原因。

`pause_turn` 一类 provider 特有信号由对应 adapter 解释；优先使用可用的 SDK typed extras，缺少对应字段时允许在该 adapter 的一个入口读取 raw，并配协议夹具。未知停止原因默认拒绝，不让业务循环任意探查 provider JSON。

provider 续传使用实际的 assistant 尾部。需要客户端结果时先处理客户端结果，不能通过补空 user 或布尔标志配合 pop 操作改变历史。运行策略限制可继续的步骤和预算，避免无终止的 hosted tool 循环。

### 6.2 `ToolCall` 是请求事实，`BoundCall` 才具有执行资格

私有构造的绑定调用需要同时证明：

1. 响应及宿主策略允许进入客户端执行阶段。
2. 调用不在 `unfinished_calls()` 中，且 `invalid_arguments` 为空。
3. 名称来自本次请求实际曝光的客户端绑定，不能执行 provider 托管能力或临时解析另一个 registry。
4. 绑定的是声明时的同一 `Arc<Tool>`，并保留原始 typed `CallId`。

```rust,ignore
struct BoundCall {
    source: ToolCall,
    tool: Arc<Tool>,
    request: Arc<RequestPlan>,
    occurrence: usize,
}
```

参数完整性不是业务参数有效性的证明。typed function 仍通过反序列化及工具校验拒绝错误字段，MCP 仍需要它的 schema/服务端校验。进入资源、排队或 I/O 前的撤销与准入检查也必须保留；早期绑定不证明晚期权限仍有效。

完整响应中的坏参数或未知工具生成明确的错误结果，其他完整且合法的调用按批次策略执行；失败或未完整结束的模型响应不能直接进入该路径。需要向模型反馈一个被宿主截断的回合时，使用 SDK `continued()` 表达有意的继续，而不是手工清除 failure/native 字段。

调用关联使用 `(attempt invocation, occurrence)`；wire `CallId` 用于模型协议配对，不能假定全局唯一，甚至不能假定同一批次唯一。工具的 invocation ID 仍标识本地实际工作。已有查询与 DTO 必须使用本地工作身份或包含 occurrence 的完整关联，防止详情命中另一次同 ID 调用。

## 7. 工具结果与上下文编辑分别建模

删除 Dolores 自定义输出中的 `Content/Json/Text` 镜像，直接使用 `rig_core::tool::ToolOutput`。使用 SDK `ToolResult` 表达成功、错误、拒绝或跳过，并通过原 `ToolCall::answer()` 形成协议结果。JSON 保留为 JSON，某种 wire 最终需要文本时由 SDK 编码器完成该投影。

工具作者保持普通的 `Result` 写法；需要上下文动作的成功值是组合：

```rust,ignore
struct ToolSuccess {
    output: rig_core::tool::ToolOutput,
    context_edit: Option<ContextEdit>,
}

type ExecutionResult = Result<ToolSuccess, rig_core::tool::ToolExecutionError>;

enum ContextEdit {
    AppendUserContent(Vec<UserContent>),
    Reset { summary: String },
}
```

这里只列出当前需要的上下文动作，不建立通用效果系统。构造器校验内容及权限，普通工具只返回 output。`ToolExecution` 保存绑定与一个结构化结果，删除独立 `ok`；模型反馈、卡片状态、重试判断和审计分类都从同一个结果派生。

`ContextEdit` 是宿主动作提议，不等于已经执行的副作用。runner 只将它应用到固定调用者及预期的 run/会话版本，动作与其应用回执通过同一会话提交边界保存。等待者已退出、会话已被重置或版本不匹配时，记录未应用的原因，不能偷偷应用到下一次运行。真正执行过的外部写操作也不能因为宿主编辑未应用就再次执行。

工具错误保留分类、代码、可重试性及来源，模型反馈与操作者诊断分别投影。Dolores 的准入/撤销等错误映射为明确的分类和业务代码，不通过字符串匹配恢复类型。typed provider 错误同理。

取消等待与实际工作结果继续分别记录。`OutcomeUnknown` 描述观察者当时不知道结果，不是 worker 已经失败；稍后完成的 worker 只能补全审计和展示，不能静默改写已经送给模型的历史。现有 V2 的监督责任与持久结果路径应保留。

## 8. 模型事实、偏好与协议编译

`ModelCapabilities` 不再承担三种职责：

- SDK `ModelSpec/ModelFacts` 承担 SDK 已表达的模型事实；Dolores 的用户覆盖应写入同一有效事实来源，使 planner 和 encoder 一致。未知模型保持未知，不能从 API 家族推导所有原生能力都可用。
- 用户选择的 Local/Native/Auto 属于工具使用偏好；生成选项使用 SDK `GenerationOptions`，provider 扩展使用 `ProviderOptions`，raw 参数仅作为受约束的扩展入口。
- 工具要求表达本次执行所需的输入/输出或宿主能力，不复用带搜索偏好的模型配置；SDK 没有表达的必要事实才增加小范围扩展。

编译顺序是：有效模型事实、目标 adapter、宿主能力、scope 视图和用户策略一起决定实际声明与绑定。`RequestPlan` 私有持有 SDK 请求及其实际客户端/provider 绑定，冻结消息、选项、目标与视图关系。不能在生成声明后再让 raw 参数悄悄改写历史、模型身份或工具策略。

工具对象只描述“普通函数、桌面控制、命令执行、搜索”等已有能力语义。wire 名称、native 声明版本、endpoint 可用性及参数编码由 adapter 产生。第三方兼容 endpoint 的自定义能力声明属于该 adapter 的配置，不让稳定工具对象永久绑定某一条协议。

“由客户端还是 provider 执行”仍是重要边界；“Function 还是 Native 编码”与它独立。一个 provider 声明可以要求客户端执行，服务端搜索也可能与本地工具同处一轮。新模型不能把这两组差异重新合并成一个 native 布尔值。

API 兼容不证明托管工具能力可用。首版官方地址限制可以保留为 adapter 的保守策略，但它只是当前支持范围，不是抽象模型。Auto 后备只发生在发请求前；`ErrorReport.retryable` 也不能单独授权重试可能已经产生远端副作用的尝试。

## 9. 回放与持久化的单一归属

SDK 负责内容 canonical/native 的选择、来源匹配和调用配对。Dolores 额外定义一个回放范围，至少区分 endpoint 配置及远端账户/工作区，不能保存密钥本身作为身份。URL 相同不等于账户相同；URL 别名是否共享范围必须是明确配置。

该范围参与未来输入投影，不修改原记录。跨范围保守移除不能传递的 native/opaque 信息，SDK 继续负责 API/provider/model/context 的兼容判断。不能由业务代码重复实现 SDK 的签名和调用配对修补规则。

会话采用 SDK `Conversation` 后，变更先经过一个提交入口，再产生轻量通知。不能同时由 SDK outbox 和现有 writer 各自拥有一条可独立提交的历史；outbox 是待保存变更，数据库提交成功才确认。失败需要使当前写入路径明确失败，不把内存变更冒充已持久化状态。

持久记录区分两类事实：

- 不可变的 attempt 观察记录：完整或部分 SDK 响应、传输失败和使用量，完整响应只在此归档一份。
- 可编辑的会话：消息、分支、回退、上下文编辑和调用结果，以显式变更持久化，并记录生成来源。

生成消息可以物化在会话中，但它不是另一份需要与原响应持续同步的可变 response。用户或工具编辑形成新的会话事实，原尝试不改写。缓存和快照可以复制数据，但必须标出派生关系，不能通过随意写 `ext_data` 建立另一份权威状态。

存储格式使用显式 envelope/codec 版本及 SDK 格式标识。升级时在存储边界转换旧记录，原始归档保持可查；不把旧字段永久塞回核心类型，也不静默把无法解码的历史当成空消息。API 展示 DTO 不暴露 raw/native 归档。

## 10. 实施与验收约束

实施从新的数据流整体推导，安排顺序只用于验证：

1. 用 SDK `Conversation` 重建上下文快照、编辑与单一持久提交入口，删除 prompt/history 双状态及空消息补造。
2. 让模型步骤消费固定请求计划和 attempt 观察结果，复用 SDK 完整/部分响应，移除第二个折叠路径；adapter 负责 provider 特有控制信号。
3. 由响应构造可执行调用批次，区分 malformed/unfinished/unknown/provider 调用及重复 ID 出现次数，再进入现有 worker 和租约机制。
4. 整体迁移结构化工具输出、错误和独立上下文动作，连通结果持久化、历史、HTTP DTO 与卡片投影，删除 `ok + output` 和错误字符串中间模型。
5. 将有效模型事实、请求偏好和协议编译贯通到配置与 UI；移除固定在工具上的 wire 契约及通用循环里的 provider JSON 判断。

必须增加的生产验证包括：

- 坏 JSON 保留可展示参数，但本地文件写入计数和 MCP 调用次数均为零；完整响应中的坏调用得到可关联的错误结果。
- stream 中已有 reasoning/opaque/文本内容随后发生错误或取消，SDK 部分响应与原始来源被记录；未定稿调用不执行，失败回合不进入成功回放。
- hosted provider 续传没有新造 user 消息；客户端结果、budget stop、过滤和未知停止原因分别验证。
- 相同 wire call ID 的两次出现映射到各自 invocation 与详情，结果顺序及错误反馈不串线。
- JSON、多模态、拒绝、超时及 provider request ID 在执行、存储和 DTO 投影中保持所需语义。
- 会话重置和观察者取消与 context edit 并发时，不编辑错误的 run，且外部副作用不被自动重试。
- 同模型/跨模型/跨端点/同地址不同账户回放；SDK 消息存储 codec 升级；数据库提交失败；重连后查询得到相同持久状态。
- 重做现有父子 `Arc::ptr_eq`、共享资源单次启动、撤销、worker 取消独立性及有截止时间的关闭回归，证明模型层改变没有破坏工具生命周期约束。

八项探针已经通过，但这些生产验收尚未因本文而完成。首版生命周期状态探索证明的是其明确的有限模型，也不证明新增的协议、结果或持久化边界。

## 11. 发布源码核对入口

以下链接固定到已安装包的提交，可复核当前类型；PR 仅解释历史动机：

- [消息与工具参数](https://github.com/0xPlaygrounds/rig/blob/98ed06d7f1c911e6e4c7fdb5d690093bc964c514/crates/rig-core/src/completion/message.rs)
- [响应与请求构造](https://github.com/0xPlaygrounds/rig/blob/98ed06d7f1c911e6e4c7fdb5d690093bc964c514/crates/rig-core/src/completion/request.rs)
- [流与 partial](https://github.com/0xPlaygrounds/rig/blob/98ed06d7f1c911e6e4c7fdb5d690093bc964c514/crates/rig-core/src/streaming/mod.rs)
- [工具结构化输出](https://github.com/0xPlaygrounds/rig/blob/98ed06d7f1c911e6e4c7fdb5d690093bc964c514/crates/rig-core/src/tool/output.rs)
- [工具结构化结果](https://github.com/0xPlaygrounds/rig/blob/98ed06d7f1c911e6e4c7fdb5d690093bc964c514/crates/rig-core/src/tool/result.rs)
- [Conversation](https://github.com/0xPlaygrounds/rig/blob/98ed06d7f1c911e6e4c7fdb5d690093bc964c514/crates/rig-core/src/conversation/mod.rs)
- [调用配对](https://github.com/0xPlaygrounds/rig/blob/98ed06d7f1c911e6e4c7fdb5d690093bc964c514/crates/rig-core/src/conversation/pairing.rs)
- [模型事实](https://github.com/0xPlaygrounds/rig/blob/98ed06d7f1c911e6e4c7fdb5d690093bc964c514/crates/rig-core/src/catalog/facts.rs)
- [可移植生成选项](https://github.com/0xPlaygrounds/rig/blob/98ed06d7f1c911e6e4c7fdb5d690093bc964c514/crates/rig-core/src/completion/options.rs)


## 2026-10-29：官方配置优先 Responses

已核对官方文档，优先协议按具体服务端点和模型区分：

| 入口 | 默认使用 Responses 的内置模型 | 参数与限制 |
| --- | --- | --- |
| OpenAI 官方 | 现有 GPT 模板 | 保持 Responses |
| DeepSeek 官方 | `deepseek-flash`、`deepseek-v4-pro` | `reasoning.effort`: none/low/high/max；旧 Flash 别名保留 Chat |
| 小米 MiMo | V2.6 Pro、Flash、Pro UltraSpeed | `reasoning.effort`: none/high，表示关闭/开启；V2.5 保留 Chat |
| 阿里云百炼 | Qwen 3.5–3.8 的已列明 Plus/Max/Flash 模型 | `reasoning.effort`；Qwen3-VL-Plus 保留 Chat |
| 智谱官方 Responses | `glm-5.3` | 独立基址 `https://open.bigmodel.cn/api/v1`；Coding Plan 与旧型号单独保留在 Chat 模板 |

按用户选择，当前 Responses 模板只启用文本和图片输入，不宣称 rig-core 0.45 编码器尚未支持的音频/视频能力。服务本身的多模态能力不等于当前客户端传输能力。

启动时执行一次 `prefer_official_responses_2026_10` 配置升级：仅匹配已确认的官方域名、路径及模型，更新 Provider 默认协议、Model 协议、参数 schema、默认参数、会话参数覆盖及输入模态；凭据不参与读取或改写。升级和标记同事务提交，失败全部回滚，后续重启不会覆盖用户重新指定的协议。自定义网关、Coding Plan 路径以及未确认支持的旧模型不自动转换。智谱旧 Provider 若混有尚未确认的型号，或依赖关闭思考的设置，保留原配置，避免更换共享基址后破坏其他模型。

参考：[DeepSeek Responses API](https://api-docs.deepseek.com/api/create-response/)、[MiMo Responses](https://mimo.mi.com/docs/en-US/api/chat/responses)、[百炼 Responses](https://help.aliyun.com/zh/model-studio/qwen-api-via-openai-responses)、[智谱 Response 协议](https://docs.bigmodel.cn/cn/guide/develop/responses/introduction)。
