# Agent 执行内核、停止与实例继承重构方案

日期：2026-10-28。状态：内核、宿主和产品调用链已切换，实施映射与自动化验证见第 18 节。第 1–17 节描述目标契约，代码中的公共 API 与模块划分以第 18 节为准；Windows 和手机多端实机验收尚未进行。

本文从可嵌入 Agent 的目标重新推导模型，不以现有 AutonomousAgent、ExecutionAgent、AgentManager、SessionActor、数据库表或回调位置为前提。允许整体替换这些结构。采用某个现有模块，必须证明它满足目标契约。

本文是 **Agent 边界、Run 生命周期、执行监督与父子继承** 的主方案，覆盖 [Dolores 目标架构](dolores-target-architecture.md) 中相关决策。原方案的 SDK canonical 类型、事务/outbox、工具与资源分离、未知外部结果等原则继续成立；旧文档中“逻辑 Run 已停止但仍有本地工作，发布普通终态”的表述由本文取代。实现进度仍单独记录，不把目标和现状混写。

2026-10-29 补充：宿主的对话持久化布局以 [会话日志重构方案](conversation-storage-redesign.md) 为准，保持每会话一个 SQLite、完整消息按 seq 追加、epoch 区分上下文；执行事实通过引用关联消息。该方案替代通用分支存储图和单数据空间数据库目标，不改变本文内核、停止和实例继承契约；对话存储新布局已实施，代码与验证见该方案第 18 节。

2026-10-30 后续设计：[Agent 通信、调度与生命周期重构方案](agent-communication-and-lifecycle-redesign.md) 定义统一 `agent` 工具、TaskScope、协作消息与 Steer 的区别、可唤醒等待及父子持续协作。该方案的生产路径已实施，相关生命周期和投递边界以新方案为准；实现落点及最新验收记录见该文第 17 节。

2026-10-31 后续设计：[Agent 环境配置与正文资源引用方案](agent-environment-and-inline-resources-redesign.md) 定义宿主配置绑定、带位置的用户消息与通用输入来源证据。该方案尚未实施；内核仍只推进标准有序内容及输入生命周期，不解析项目或资源标记。

## 1. 目标与判断标准

Agent 是一个可嵌入的执行内核：接收已经装配好的上下文和能力，推进模型与工具循环，管理确定的执行状态，并通过抽象接口报告事实。数据库、项目、产品会话、HTTP、窗口、安装器和消息广播属于宿主。

简洁落实为一个决策者、一套工作监督、一条可靠记录路径。优雅落实为状态、身份和所有权能够组合，取消与失败不需要另走一套旁路。通用落实为同一内核可装配内存实现、SQLite、不同模型适配器、本地工具、MCP 和其他宿主，无需识别它们的产品名称。

不以 trait 数量、文件大小或少改代码评价模型。保留一个概念，需要说明它拥有的独立语义；引入一个可选扩展，需要给出具体使用场景及其失败契约。

### 1.1 必须满足的不变量

| 编号 | 约束 |
| --- | --- |
| A01 | 内核不导入 SQLx、SQLite、Axum、Tauri、安装器实现、产品 Session DTO 或产品事件 singleton |
| A02 | 每个 Agent 只有一个执行上下文写入者；同一 Agent 最多一个 Active 或 Draining Run，Queued 可以有多个 |
| A03 | 每次接受运行先分配稳定 RunId；停止请求明确绑定该 Run，不能取消后来启动的 Run |
| A04 | 停止意图与实际执行准入共享一个原子边界；停止之后不再产生该 Run 的新准入 |
| A05 | 每份实际工作在启动前进入监督；等待者断开、任务返回或控制器退出不转移监督责任 |
| A06 | Run 进入 Finished 前，它拥有的本地工作、子 Run 和必要提交已经收尾 |
| A07 | 不可确认的远端副作用保持 Unknown；本地任务结束不被描述为远端已停止 |
| A08 | 父子继承的每个 ToolId 都解析到同一个 Arc<Tool>；派生过程不调用工具工厂 |
| A09 | 工具实例身份、工具视图、资源代次和每次调用状态分别表达 |
| A10 | 子级无根域关闭权；停止子级不会关闭父级或其他分支仍使用的共享资源 |
| A11 | 任意模型或工具外部执行具有已确认的准入事实；结局只有一个真实记录者 |
| A12 | 持久化失败或提交结果未知时，不继续依赖该提交的外部操作，不伪造成功 |
| A13 | 观察通知可以丢失或重订阅，可靠执行事实不能依赖某个观察者在线 |
| A14 | 迟到结果可追加审计，不能静默修改新 Run 的上下文、状态或工具对象 |
| A15 | shutdown、超时、取消重试共用既定绝对截止时间，等待者不能重新拥有或重启关闭 |
| A16 | 不完整关闭保留所有权与索引，不能移除旧实例后再为同一 Agent 启动新写入者 |
| A17 | 模型调用声明与客户端执行绑定来自同一冻结计划；流式未定稿参数不可执行 |
| A18 | 已接受的命令或工作提交支持稳定键判重；不把远端副作用声明为通用 exactly-once |
| A19 | 策略、订阅者和宿主扩展都不能绕过取消、授权、预算、实例继承或可靠记录 |
| A20 | 取消当前 Run 不永久取消 Agent；下一 Run 使用独立取消状态 |
| A21 | 活跃 Run 可立即接受定向补充消息；消息接受不等待模型、工具或整个任务完成 |
| A22 | 补充消息只在一致性边界应用一次；已发模型请求不被原地修改，新请求带明确输入水位 |
| A23 | 有待处理的定向输入时不能正常完成当前 Run；与关闭竞争的输入必须得到确定回执 |

这些是实施验收条件，不是仅凭文档或 Rust 类型即可证明的性质。

### 1.2 覆盖范围与保证边界

本方案覆盖进程内异步执行、多个 Run、结构化子 Agent、长期资源、模型流、工具调用、等待用户、重试、恢复、取消、关闭及宿主持久化故障。

网络断开或请求取消后，远端可能继续执行。没有远端幂等键、操作凭据或查询能力时，不能同时保证不漏执行和不重复执行。Unknown 是信息状态，不能通过超时或重试变成 Known。

同一个内存实例的保证只针对同一个活跃根域。进程重启、根域重建或跨设备执行都会产生新实例；分布式部署需要实际的远端代理和资源所有权协议，不能把相同 ID 当成相同 Arc。

## 2. 四个执行概念与公共边界

| 概念 | 唯一职责 | 生命周期 |
| --- | --- | --- |
| Agent | 可持续接受输入的执行身份、定义及连续上下文 | 跨多个 Run |
| Run | 一次可在执行中接受用户修订的任务、停止意图和终止原因 | 首个输入接受至工作收尾 |
| Work | 一份实际异步工作的身份、准入、控制和结算 | 启动前登记至结局可靠记录 |
| Resource | 多份工作可共享的长期外部状态 | 从启动到根所有者确认关闭 |

Tool 是能力对象，ToolScope 是能力视图；它们沿用独立的工具模型，不再兼任 Agent、Run 或 Resource。Step、请求计划、队列、事件、状态快照是上述执行概念的组成或投影，不各建一套所有权管理器。

公共使用面只有：

- AgentRuntime：装配根 Agent，拥有整棵树的实际任务和长期资源。
- AgentHandle：启动 Run、提交有版本约束的定义/上下文变更、查询和关闭。
- RunHandle：针对固定 Run 的运行中补充消息、停止、等待、输入响应和事件订阅。
- 注入端口：模型执行、工具能力、可靠记录，以及纯决策策略。

AgentDefinition 是配置值，不是运行对象；AgentEngine 是状态转换函数，不是第二个 Agent 管理器；控制循环与工作监督是 AgentRuntime 的内部职责，不分别暴露多套 manager。

### 2.1 依赖方向

~~~mermaid
flowchart TD
    APP[apps 宿主：进程和退出] --> SERVER[dolores-server：产品用例]
    SERVER --> HOST[宿主装配：Session 到 Agent 映射]
    HOST --> KERNEL[dolores-core：AgentRuntime / AgentEngine]
    HOST --> ADAPTERS[dolores-infra：具体端口实现]
    KERNEL --> PORTS[执行契约 / SDK canonical 类型]
    ADAPTERS --> PORTS
    ADAPTERS --> IO[SQLite / Rig driver / MCP / 文件和进程]
    KERNEL --> SNAP[只读运行快照与观察事件]
    SNAP --> HOST
~~~

Rust 依赖只向契约方向指向。图中快照/事件回流是数据流，不表示 core 依赖 server。

内核可依赖 Tokio、取消/调度原语和 SDK canonical 消息类型。语义纯粹不要求把异步执行排除出去；它要求业务策略和具体 I/O 实现不反向进入内核。

### 2.2 宿主映射

Dolores 的 Session、Project、工作区选择、默认模型、默认环境、账户和访问权限属于宿主。宿主将它们装配为 AgentDefinition、ModelBinding、ToolScope 和已经授权的输入。

AgentId 不等于 SessionId；即使产品初期使用相同字符串，也由适配器保存映射，内核不得据此查询产品表。

外部客户端只持有服务 API 引用；关闭浏览器、收起窗口、HTTP 调用超时和 WebSocket 断开都不停止 Run。宿主进程退出才进入 Runtime 的关闭流程。

## 3. Agent 与上下文所有权

### 3.1 AgentDefinition

定义包含系统指令、模型选择策略、生成/运行预算、上下文策略和允许的编排行为。它不包含数据库连接、SessionStore、通知总线、安装器管理器或任意服务定位器。

每个被接受的定义变更都有 revision。模型、规则和生成选项在下一次 Step 边界生效；已冻结请求不被中途修改。一次网络重试沿用原计划；更换目标属于新的 Step 决策。

Agent 的上下文只有 AgentRuntime 的该 Agent 控制器可以推进。宿主可提出历史编辑命令，但必须携带期望版本；有活跃 Run 时明确拒绝冲突编辑，或者先走显式停止、收尾、编辑流程。运行中追加用户消息是本章定义的普通输入能力，不属于历史编辑，也不要求先停止 Run。

身份只在具有独立语义时增加：AgentId 是长期执行身份，RunId 是一次已接受意图，StepId 是一次冻结决策，WorkId 是一份实际工作，RuntimeId/ScopeId 分别表示根实例与调用者能力范围。WorkId 承接原设计的 InvocationId，不同时维护两个等价身份。模型 attempt 本身就是 Work，不再创建与其等价的 AttemptId；SDK 的 wire call/request ID 原样作为协议关联字段保存。

### 3.2 历史的输入与恢复

首次创建时，宿主可提供 BootstrapContext；已有 Agent 则通过 Journal 的恢复快照装载上下文。后续普通 start 只提交新输入或继续意图，不能每次传一份历史覆盖内核中的上下文。

临时一次性 Agent 也使用相同 API：内存 Journal 保存其上下文，结束后由所有者关闭。临时模式不绕开 Run、Work 或实例继承规则。

SDK Conversation/Message/Response 等能够表达的事实直接使用 SDK 类型。Dolores 仅增加运行归属、分支版本、提交和副作用知识等独立语义，不建立逐字段同步的消息镜像。

### 3.3 输入目标：新任务、运行中补充与定向回答

一个 Agent 最多拥有一个 Active 或 Draining Run；用户无需等待它结束就能继续发送消息。输入目标具有明确语义：

| 目标 | 含义 | 是否创建 Run |
| --- | --- | --- |
| NewRun | 新任务，可在前一任务执行时进入 Queued | 是 |
| Run(RunId) | 补充、纠正或引导这个正在执行的任务，即 steer | 否，保持原 RunId |
| InputRequest(RequestId) | 回答一个明确等待中的问题 | 否，按对应请求约束应用 |

没有活跃任务时，普通发送创建 NewRun；有 Active Run 时，Dolores 的普通发送默认投递 Run(RunId)。显式“作为下一任务排队”才创建另一个 Queued Run。Draining 已选定终止意图时，定向 steer 返回 RunClosing，界面保留内容并允许显式作为新任务发送，不悄悄把它换投给另一个 Run。

底层 API 不通过“发送时大概还活跃”的客户端猜测定位目标。客户端提交明确 RunId，服务端在接纳时原子检查；幂等重试沿用同一输入身份及实际目标。跨端消息按 Journal 提交顺序排序，不按设备时间戳。

底层使用统一 InputSubmission，包含 target、command_key 和 SDK 用户内容；start、steer、submit_input 是对不同目标的类型化便利入口，复用输入记录、判重和回执，不分别再造消息/队列管理器。

NewRun 的输入与 Queued Run 同一次可靠提交。steer 只为原 Run 追加输入事实，不重置 Run 预算、取消状态、工具实例或子级所有权。已有排队任务不会被它隐式合并或删除。

### 3.4 Run inbox 与接受回执

每个 Run 的 inbox 是 Journal 中定向输入的待处理投影，不是另一份可丢失的消息队列。原始输入保留 InputId、CommandKey、目标、内容/附件引用和提交顺序；宿主保存用户身份与权限来源，内核不识别产品账户。

~~~rust,ignore
let input = run.steer(SteeringInput {
    content,
    command_key,
}).await?;
// InputReceipt { input_id, run_id, accepted_revision, state: Accepted }
~~~

steer 仅等待输入可靠接受与回执，不等待当前工作退出。附件准备可以作为独立受监督准备工作进行；准备尚未完成时返回可查询的 Pending 回执，不谎称已接受完整输入，也不把控制通道堵在附件上传上。

输入状态为 Accepted → Applied(context_version)，或 Accepted → NotApplied(reason)。Applied 表示已加入后续模型上下文，不证明 provider 已经读取、理解或完成该指令。InputRequested 的回答还有自己明确的请求结果，不把普通 steer 偷偷解析成表单回答。

时间线可以在接受时先显示消息，模型上下文则在旧调用/结果关联完整后采用；这两种顺序具有不同用途。它们通过同一个 InputId 关联，不能在采用时再生成第二条可见用户消息。

每条新的逻辑输入使用新的 CommandKey；网络重试沿用原键。同一个 CommandKey 重试只返回同一 InputId，不重复显示消息或附加上下文。相同键不同内容、目标不同或权限不符均明确冲突。inbox 有明确容量与内容上限；容量不足返回 Backpressure，不能静默丢弃消息。

### 3.5 接受后让旧 Step 失效，在安全边界采用

新增消息不会修改已经发出的模型请求。每个冻结计划额外记录 input_watermark，值来自该计划已采用的最后一条输入的 Journal 顺序；它是已有提交顺序的投影，不另造可独立漂移的“消息代次”。

默认采用顺序：

1. 在短控制边界为这个输入预留接纳责任，并冻结旧 Step 的后续准入；提交输入接受事实。
2. 向客户端返回 Accepted，立即显示用户消息及“待采用”状态。输入和停止入口均不等待正在运行的工具。
3. 让旧 Step 的已准入工作按 driver 契约取消或到达安全结束点，保存完整/部分观察及明确的 NotDispatched/Unknown；未准入的旧调用不再执行。
4. 当前 Step 必须交代的工作、子 Run 和结果记录已经收尾后，以提交顺序选取 inbox 的一个连续前缀。
5. 在同一提交中追加这些用户内容到 SDK 上下文，并记录每条 InputId 的应用回执。
6. 按最新上下文和输入水位编译新 Step，继续同一个 Run；只有输入检查与准入再次通过后才发出新请求。

这个重规划过程是 Active 内的正常推进，不选择 Run 的终止意图，不把 RunControl 永久取消后再重置。被替换的工作以 SupersededByInput 记录取消原因；停止整个 Run 才使用 Interrupted 的收尾路径。

输入接纳预留由 Runtime 拥有并进入必要提交监督，调用者掉线不释放它。明确提交失败时回滚该预留，未接受的消息不会永久冻结任务；提交结果未知时保持输入栅栏并查询同一 CommandKey，不能让可能已接受的修订被旧 Step 越过。用户停止始终可直接关闭 Run 准入，不等待这个查询。

释放失败输入的预留只移除该输入的临时栅栏，不能重新打开已经因停止或结束而关闭的 Run。没有其他输入待处理且 Run 仍可推进时，原 Step 才能继续正常准入。

### 3.6 不同执行阶段的响应

| 当前阶段 | steer 被接受后的行为 |
| --- | --- |
| 尚在准备输入/编译请求 | 先采用待处理消息，再冻结新计划 |
| 模型正在生成 | 取消或结束旧 attempt，保留 SDK partial，拒绝其未准入工具；随后带补充内容重新请求 |
| 模型包含 provider 在途操作 | 本地取消不等于远端撤回，按 Known/Unknown 记录，不隐式重放 |
| 工具正在执行 | 旧 Step 后续调用被冻结；已运行工具协作取消、终止拥有的进程或完成必要的不可取消操作 |
| 子 Agent 正在执行 | 对旧 Step 所属子 Run 请求因父级重规划而停止并收尾；补充内容不自动广播到各子上下文 |
| 正在等待用户 | 普通 steer 使已被替代的问题请求以 Superseded 原因关闭，模型带新消息重新决定；明确回答仍走 InputRequest |
| 正在压缩/恢复 | 在上下文变更提交边界保留未采用输入，压缩不能吞掉它；新计划必须含最新水位 |
| 已 Draining/Finished | 返回目标关闭/结束及原输入回执，不能使旧 Run 复活或偷偷换投 |

不具备安全终止能力的单次工具可能使“采用”延迟，但消息可以立即发送并持久接受。界面展示“等待当前工作收尾”及阻塞的 Work 引用。通用框架不承诺任意不可控外部操作能被即时撤回；用户不需要等整个任务执行完才补充要求。

连续消息可在下一次请求中共同采用，原始顺序、身份和内容全部保留。新消息到达采用前缀形成之后，应继续进入后续前缀，并阻止旧水位计划的新准入；不能以批量合并为由跳过单条回执。持续输入受同一 Run 的预算和限流约束，不无限延长任务。

### 3.7 与完成、停止和失败的竞争

输入接纳预留、旧 Step 准入、正常 Completed 意图的选定经过同一个短控制边界：

- steer 先获得接纳预留：正常完成必须等待提交解析及 inbox 采用，新输入不能落在 Completed 后却没有被处理。
- 正常完成先选定 EndIntent：steer 明确返回 RunClosing；不会“接收成功但永远不读”。
- 用户停止、预算耗尽或不可恢复失败仍可在输入待处理时终止 Run；已接受而未采用的输入可靠记录为 NotApplied(reason)，保留内容和显式重新提交入口。
- 未解析的输入提交是必要责任，不能在返回 Finished 前丢下它；最终确认接受的输入必须有 Applied 或 NotApplied 结局。
- 旧 attempt 的最终回答与新输入竞争时，回答保留为旧 Step 的观察；有待处理输入则继续同一 Run，不提前广播 Completed。

消息“已发送”、上下文“已采用”和任务“已结束”是不同事实，不能复用一个 busy 标志或一个完成时间推导。

### 3.8 队列、后代与预算

NewRun 队列按接受顺序消费。停止活跃 Run 只影响它及其结构化后代；已有 Queued Run 保留，agent.shutdown 取消它们。显式“停止并清空队列”是独立操作。

同一 Run 的 steer 保持父子工具实例关系。旧子 Run 收尾后，如果新计划需要子 Agent，通过原实际父 Scope 再派生，仍使用同一根 ToolPool；不能因补充消息重新装配工具。

重规划使用单次 Work/子 Run 的取消能力，不关闭根资源，也不取消父 Run 自身的长期生命线。它仍消耗该 Run 的原预算；重复补充消息不能绕过模型调用次数、任务期限、派生深度或容量上限。

## 4. 端口、策略与回调

### 4.1 最小扩展面

| 边界 | 输入与输出 | 失败与所有权 |
| --- | --- | --- |
| ModelPort | 冻结的模型计划 → 受监督的模型观察 | 取消、部分响应、provider 副作用和协议事实由 adapter 给出 |
| ToolScope | 视图与 BoundCall → 相同工具对象上的工作 | 资源、权限、冲突和调用者上下文由统一监督执行 |
| AgentJournal | typed 执行事实 → 已确认的提交回执/可恢复快照 | 原子、判重、写入许可和未知提交结果有明确契约 |
| AgentPolicy | 不可变执行快照 + 观察 → 决策提议 | 无外部副作用；内核验证提议并执行 |
| subscribe / snapshot | 观察事件或版本化快照 | 订阅者只观察，不持有推进或关闭权 |

ModelPort 具有“启动受监督 attempt、返回可归档观察与终止证据”的语义。Rig 接入直接组合 SDK driver、canonical 响应与能力编译；不为 SDK 每个字段、流事件或方法再造一层机械转发 trait。后续 SDK 发生语义变化时重新评审 adapter 与计划模型。

ToolScope 本身不新增一套工具工厂 trait。普通函数、MCP 和 provider 能力在定义与声明阶段共享能力模型；provider 真正执行的能力归于模型 attempt，不能伪造为本地工具 Work。

AgentPolicy 是可替换的纯决策规则；标准策略实现模型/工具循环。重试、压缩、恢复子 Run 等可通过受约束提议表达，无需在内核判断工具名或产品场景。改变策略只能改变选择，不能修改强制不变量。

### 4.2 接口形状

下面描述语义边界，省略辅助类型、异步 trait 的具体表达及错误映射。实施时可以精简名称和包装，不能弱化契约。

~~~rust,ignore
struct AgentDefinition {
    instructions: Instructions,
    policy: Arc<dyn AgentPolicy>,
    limits: RunLimits,
}

struct RootBindings {
    model: Arc<dyn ModelPort>,
    tools: ToolRoot,                 // 所有权对象，不可 Clone
    journal: JournalBinding,         // 恢复/提交端口及独占许可
}

let runtime = AgentRuntime::new(runtime_limits);
let agent = runtime.open_root(definition, bindings).await?;
let run = agent.start(StartRun {
    input,
    command_key,
    expected_context,
}).await?;

let input_receipt = run.steer(SteeringInput {
    content,
    command_key: steer_command_key,
}).await?;
let receipt = run.request_stop(StopReason::User); // 固定 RunId，非异步排队
let report = run.stop_until(deadline).await;       // 等待既有停止的收尾
let outcome = run.wait().await?;
let shutdown = agent.shutdown_until(deadline).await;
~~~

start 的成功表示 Queued Run 与输入已经被 Journal 接受并确认；steer 的成功只表示补充输入已被原 Run 接受，不等待其执行结束。命令提交结果未知时返回带稳定键的 Pending/Unknown 回执，调用方查询同一个命令；不能换新键再执行一次。

RunHandle 的 Clone 只复制观察/控制能力，不复制运行对象。丢弃所有外部 RunHandle 不取消运行，Runtime 仍持有所有权。

### 4.3 回调的边界

不把正确性建立在任意位置调用若干 before/after 回调上。扩展位置按语义分类：

| 需求 | 扩展方式 |
| --- | --- |
| 将会话、技能、附件转成首个上下文 | 宿主在 bootstrap 或 start 前准备输入；耗时工作进入监督 |
| 改变下一步、重试、预算、压缩决策 | AgentPolicy 返回 typed DecisionProposal |
| 任务途中补充、纠正要求 | RunHandle.steer → 可靠 inbox → 一致性边界应用，不改在途请求 |
| 保存执行事实、构建读模型、生成 outbox | AgentJournal 原子提交 |
| 显示文本增量、日志、指标、通知 | 事件订阅者/观察器 |
| 请求用户回答 | 持久 InputRequested 事实 + RunHandle.submit_input |
| 更新产品任务计划、浏览器状态等 | 宿主装配的工具或显式宿主命令 |
| 变更运行中的模型或规则 | 有版本约束的 Agent 命令，在 Step 边界采用 |

DecisionProposal 可包含 InvokeModel、InvokeTools、AwaitInput、SpawnChild、TransformContext、Finish 等已授权动作。提议不能携带 SQL、任意闭包、裸 JoinHandle 或重新装配工具的 factory。

策略在不变输入下应给出可重放决策；需要时钟、随机数或外部配置时，将它们作为已记录输入传入。策略执行不能无限占用异步 executor；内核限制一次决策的工作量，扩展中的网络/重计算应转为 Work。

观察器不在执行关键路径内同步调用；桥接为 callback 时由宿主 adapter 消费事件。观察器异常、阻塞、注销和重入不阻塞停止，不触发模型重试。策略异常则是 typed PolicyFailure，进入统一收尾。

## 5. 唯一控制器与工作监督

### 5.1 AgentEngine 是状态转换

~~~text
transition(CommittedAgentState, InputOrObservation, Policy)
    -> Decision {
         facts_to_commit,
         work_to_authorize,
         context_changes,
         next_state
       }
~~~

AgentEngine 不发 SQL、不广播消息、不生成脱离监督的任务。模型流解析由 SDK/adapter 完成，Engine 只处理有来源的完整/部分观察和决策。

AgentRuntime 的控制器顺序应用已提交决策；耗时模型调用、工具、资源启动、输入准备和提交都由可追踪工作推进。控制循环不得持有 mailbox guard 或同步锁等待这些操作。

“只有一个决策者”不等于所有工作串行。控制器一次只推进一个状态版本，独立工具与资源 I/O 可并发；结果按冻结的调用位置确定性投影。

### 5.2 Work 的生命周期与权限

~~~text
Reserved -> Admitted -> Running -> Recording -> Settled
    \           \          \
     \-----------\-----------> Cancelling -> Recording -> Settled
~~~

Reserved 尚无外部执行资格。准入关闭后的 Reserved 工作产生 NotDispatched 观察。已经 Admitted 的工作必须由监督者跟踪，不能只从队列里删除。

每份 Work 至少拥有：

- WorkId、AgentId、RunId 和可选 Step/父工作来源。
- 固定请求或 BoundCall；实际使用的 ToolId、ResourceId 和代次。
- 唯一实际执行者与只读观察通道。
- 取消能力、冲突占用、执行截止时间及结算许可。
- 原始执行观察与可靠记录状态。

结果内容继续复用 SDK 类型；外层只补充 SDK 无法表达的 Unknown、NotDispatched、终止证据和执行归属。

监督者不持久保存“工作已结束”和“工作已提交”两个可互相覆盖的布尔值。Recording 是明确的阶段：执行已经返回，结局尚未确认保存，责任与必要租约仍保留。

driver 的控制契约具有四个必要部分：构造 operation 本身无外部效果；实际 operation 只在 supervisor 登记并准入后启动；取消/本地强制终止能力在启动前可注册；最终观察明确说明本地任务是否真正结束及外部结果认识。原生 async 任务、子进程和远端请求都经过这个契约，不要求它们使用相同的物理终止方法。

普通函数的适配器由框架提供，复杂 driver 负责自己的内部任务和部分启动清理。driver 不得把内部任务逃逸到未登记的全局线程/任务；cancel hook 也不得阻塞短临界区，取消信号与后续清理工作分别调度。模型流的每个增量是同一 Work 的观察，不为每个增量创建 Work。

### 5.3 工作图、编排与预算

Run 拥有其模型/工具工作和所派生子 Run。资源启动、资源后台循环属于根域，多个 Run 可等待同一份启动工作，不强行归属于第一个等待者。

等待子 Run、等待用户输入、等待共享资源不得占用后续工作需要的 I/O permit 或整树写锁。协调以资源/冲突键为范围；缺少并发安全声明的同一资源操作可以保守串行，不用全局写锁阻塞整棵 Agent 树。

预算覆盖排队、启动、实际执行、重试和收尾。区分：

- Run 的任务/时间/模型调用预算。
- 根域的 I/O、资源、后代数量及最大深度预算。
- 资源自己的启动与关闭预算。
- 宿主统一的 shutdown deadline。

父级预算不能被新建子 Run 绕过。计数与准入同一次短提交；后代容量满时立即拒绝或在未占用任何后代运行额度时等待，不能形成父等待子、子等待孙且耗尽额度的环。

## 6. 可靠记录不等于观察通知

### 6.1 一个 Journal，两个权限范围

AgentJournal 是一个语义端口。它可映射同一 SQLite 事务存储，也可实现为内存状态；内核只依赖其契约。

这个端口提供收窄的写入句柄：

- ControlWriter：该 Agent 唯一控制器拥有，不可 Clone；提交输入接受/采用、Run/Step 决定、上下文应用和观察回执。
- WorkRecorder：只可结算已授权 Work 的实际观察；不能接受新 Run、编辑上下文或改变 Agent 定义。

这是同一存储端口的权限拆分，不是两份日志。实际数据库可由一个写入器排序全部事务，worker 不需要等待控制器在线才能保存结局。

核心操作形状：

~~~rust,ignore
trait AgentJournal {
    async fn open(&self, agent: AgentId) -> Result<JournalLease, JournalError>;
}

struct JournalLease {
    restored: RestoredAgent,
    control: ControlWriter,
    work: WorkRecorderFactory,
    ownership: JournalOwnership,     // 关闭不完整时仍由监督者持有
}

// 句柄内部委托给宿主实现；以下是逻辑操作，而非固定 Rust 类型定义：
control.commit(commit_key, expected_revision, facts, reservations)
control.resolve(commit_key)
work_recorder.settle(work_permit, observation)
~~~

恢复快照含输入/inbox、每条输入的采用或未采用回执、上下文、Run/Step、冻结计划、工作及观察回执。宿主实现决定物理表与编码；不能把业务 SessionStore 塞回 JournalLease。

原子批次由 typed facts 定义。SQLite adapter 可在同一事务内更新产品时间线、命令回执和 outbox；宿主业务需要额外原子变更时在 adapter 的同一次提交内完成，不让 Agent 再调用第二个产品数据库。

### 6.2 记录顺序

| 边界 | 必须先确认的事实 | 确认后才可做 |
| --- | --- | --- |
| 接受新任务 | 首个输入、Queued Run、CommandKey 回执 | 返回“已接受”及固定 RunId |
| 接受运行中补充 | InputId、原 RunId、内容/工件、提交顺序和命令回执 | 返回 Accepted，不等当前任务结束 |
| 采用补充输入 | 连续输入前缀、上下文变更与逐条应用回执 | 用新 input_watermark 编译后续计划 |
| 冻结 Step | 上下文版本、模型绑定、请求计划 | 为该计划登记 attempt |
| 外部执行 | Work 身份、固定输入、执行意图和结算许可 | 申请最终准入并交给 driver |
| 工作返回 | 原始完整/部分观察与本地终止证据 | 释放结算责任、允许依赖该结果的决定 |
| 结果进入上下文 | 观察来源、上下文变更与观察回执 | 下一次模型请求 |
| Run 结束 | 无本地活动工作的证据和最终结果 | 对外发布 Finished |
| 资源关闭 | close 真实结局 | 发布干净的根域关闭结果 |

执行意图已保存而结果缺失，不证明外部调用发生过；恢复时保守归为 Unknown。能够证明从未准入的工作才是 NotDispatched。

所有提交使用稳定 CommitKey 和期望版本。相同键/相同语义返回原回执；相同键/不同内容明确冲突。提交响应丢失时查询原键，不能重做已经授权的外部效果。

ControlWriter 的 epoch/fence 在新写入者打开前转移；内存句柄不能伪造有效写入权。WorkRecorder 只保留旧工作结算能力，重开 Agent 不能使它编辑新上下文。

### 6.3 Journal 故障

- 提交明确失败：停止依赖该提交的推进；已开始的工作仍受监督。
- 提交结果未知：进入 Recording/存储阻塞状态，查询同一 CommitKey，不能猜测 COMMIT 是否发生。
- 停止信号：直接关闭内存准入并取消执行，不等待数据库恢复；停止意图尽快提交。
- 结局保存失败：保留原始观察与结算责任，不对外宣称持久 Finished。
- 持续故障到 shutdown deadline：返回不完整报告，保留尚未保存内容的责任或明确交接给宿主恢复设施。

恢复能力依赖 Journal 的声明。MemoryJournal 只保证本进程原子性，不承诺崩溃恢复；DurableJournal 才可宣称提交在重启后可恢复。不允许为了“内核无数据库”默认丢弃可靠性。

Journal 调用本身进入受监督提交工作，停止入口不经过它的排队锁。关闭时提交器最后退出，先于它的关闭必须完成所有 worker 的结局写入。

### 6.4 事件和快照

区分可靠事实与短期进度：

- 已提交事实：RunAccepted、InputAccepted、InputApplied、InputNotApplied、StopRecorded、StepCommitted、WorkRecorded、ContextAdvanced、RunFinished、ResourceClosed。
- 短期进度：模型文本/推理增量、工具进度、排队位置、收尾进展。

短期事件可合并或丢弃，消费者落后时得到 Gap/ResyncRequired。模型预览和进度有界保留，大输出进入工件，不建立无限内存队列。

持久事实的可重放查询由 Journal 提供，事件分发是其投影。停止响应期间允许立即返回 LocalStopReceipt；只有 Journal 确认的终态才作为可靠 RunFinished 广播。

快照分别携带 Runtime/Boot 身份、Agent/Run 身份和单调 revision。产品持久状态使用 Journal commit revision，实时监督状态使用 runtime revision，二者不冒充同一版本。订阅先建立，再查询；迟到事件不能覆盖新 Run。

## 7. Run 状态与停止契约

### 7.1 状态表达

~~~rust,ignore
enum RunState {
    Queued,
    Active { stage: Stage },
    Draining { intent: EndIntent },
    Finished { outcome: RunOutcome },
}

enum Stage {
    Preparing,
    CallingModel,
    ExecutingTools,
    AwaitingInput,
    Recovering,
}

enum EndIntent {
    Completed,
    Interrupted(StopReason),
    Failed(Failure),
    Limited(LimitReason),
}
~~~

Draining 表示已经关闭准入，正在收尾。UI 将 Interrupted 意图下的 Draining 显示为 Stopping，其余显示为 Finalizing。不存在“标记 Completed 后仍有本地旧工具运行”的普通路径。

RunOutcome 保存终止原因、最终内容、用量、实际结果引用和未确认远端效果。AgentPolicy 不能因为“已经有最终文本”绕过 Draining。

EndIntent 表示“为什么停止推进”，收尾报告表示“最后确认了什么”，二者没有相互覆盖的 status 字段。标准展示按以下规则推导：

| 意图与收尾事实 | 最终展示 |
| --- | --- |
| Completed 且必要工作正常收尾 | Completed |
| Interrupted(reason) | Interrupted，附收尾故障及 Unknown |
| Failed(error) | Failed，附原始故障及收尾报告 |
| Limited(reason) | Limited，附预算原因及收尾报告 |
| Completed 但发现致命收尾故障 | Failed(Cleanup)，保留原 Completed 意图作为来源 |

正常 Completed 提议只能在必需的模型/工具/子 Run 观察已经取得、没有输入接纳预留且 inbox 不存在未采用输入时选定；不能以收尾阶段替代本应等待的语义结果。已经拥有的本地终止/记录责任仍必须完成。Work 的 Unknown 也不能被通用策略自动当成正常完成依据。

~~~mermaid
stateDiagram-v2
    [*] --> Queued: 输入接受并提交
    Queued --> Active: 消费输入
    Queued --> Draining: 排队取消
    Active --> Draining: 完成 / 停止 / 失败 / 预算
    Draining --> Finished: 工作收尾且必要提交已确认
    Finished --> [*]
~~~

stop、deadline、模型完成、协议错误的竞争，由同一个 RunControl 的短原子操作选择 EndIntent。只有一个意图胜出；已选意图不可被迟到事件改写。Completed 也先关闭准入，再处理必要的收尾与最终提交。

由 provider 主动中止、连接故障或 adapter 自身终止产生的取消，需要保存其真实来源；没有对应 Run 停止意图时不能冒充 User interruption。取消令牌自身不携带完整业务原因，原因由 RunControl 的一次性意图提供。

停止晚于一个已选的完成意图时返回 AlreadyFinalizing/AlreadyFinished；不能在最终提交完成后把 Completed 改为 Interrupted。执行故障、用户停止、预算触发各自保留真实来源。

### 7.2 三种公共操作

| 操作 | 含义 | 返回 |
| --- | --- | --- |
| request_stop(reason) | 为固定 Run 记录进程内停止意图并立即关闭新准入 | AcceptedLocal / AlreadyStopping / AlreadyFinalizing / AlreadyFinished |
| stop_until(deadline) | 请求或加入既有停止，等待它在截止时间内收尾 | Finished(outcome) 或 Pending(report) |
| agent/runtime.shutdown_until(deadline) | 关闭输入、全部 Run、后代及根资源 | 带残留责任的 ShutdownReport |

AcceptedLocal 明确只证明进程内停止意图已生效；它与 StopRecorded 的持久回执区分。HTTP API 可返回 202 加 RunId 与状态查询入口；网络超时重试同一个 Run，不取消“当前某个未指定 Run”。

wait 的取消仅取消这个等待者。stop_until 的调用方掉线不会重启、撤销或转移停止任务。每个 Run 的实际收尾期限来自 StopPolicy/父级期限，重复调用等待接口不会延长它。

Run 的业务失败和用户中断都由 RunOutcome 表达。若 wait 返回 Result，其 Err 只表示观察链/运行时本身不可用等观察错误；不能再次用 Result::is_ok 推导 Completed。停止引发的真实清理错误作为 outcome/report 的证据保留。

### 7.3 停止与准入的线性化点

RunControl 是唯一的进程内准入闩锁，保存一次性终止意图；取消令牌是这个意图的传播机制，不是第二份可独立修改的 Run 状态。

1. Work 先登记并确认必要执行意图，尚未获得实际准入。
2. supervisor 在短原子边界检查 Run、根域、权限、预算和资源代次。
3. 准入成功记录 Admitted 并返回一次性许可，driver 开始执行；这个边界不跨网络 await。
4. request_stop 在同一个闩锁上关闭准入，再传播取消。
5. 已 Reserved 但未准入的工作记录 NotDispatched，已准入的工作进入收尾。

保证是“停止之后没有新准入”。已经准入而刚要进入 I/O 的工作，仍属于停止前已拥有的工作；调度和网络无法提供“点击停止后外部绝不会出现任何新可见效果”的通用承诺。driver 在可控制的最后边界再次检查取消，减少这种窗口，并报告真实执行认识。

创建子 Run、provider attempt、重试、资源等待后调用都经过这个边界。不能仅在 for 循环头检查一个布尔值。

### 7.4 每类工作的收尾方式

| 类型 | 停止动作 | 可以确认的结论 |
| --- | --- | --- |
| 模型流 | 取消本地请求，取 SDK 允许保存的 partial，退出读取并记录 | 本地读取已结束；provider 托管效果按证据 Known/Unknown |
| 一次性脚本 | 取消解释器，必要时终止拥有的进程树，reap 并排空输出 | 受管理进程及后代已退出；文件/网络副作用不会自动回滚 |
| MCP/RPC | 向实际请求发送取消；等待支持的确认/结果；结束本地等待并记录凭据 | 无远端确认时仅确认本地收尾，外部结局为 Unknown |
| 本地 async 工具 | 协作取消，等待其真实返回/回滚或有契约的本地终止 | 按 driver 证据归类 |
| 非取消安全操作 | 禁止新工作，继续监督并尝试 driver 的终止能力 | deadline 到达仍未结束则 Pending，不能假装失败后释放占用 |
| 用户输入等待 | 使本 Run 的输入请求进入 Canceled，拒绝迟到回答 | 不遗留仍可提交的 pending 请求 |
| 子 Run | 关闭父级派生准入，沿此次运行的子树传播停止，等待收尾 | 本 Run 派生的本地子工作不再运行 |
| Journal 提交 | 按 CommitKey 继续解析真实结局 | 不能因取消等待而推断未写入 |

MCP 的取消针对调用，不通过关闭所有父子共用连接来实现。协议不支持取消时报告能力限制及 Unknown，不隐式重发。

同步阻塞工具不能用任意线程 abort 伪装成停止：需要独立进程或可验证的协作终止契约。普通 Rust future 的 drop 只有在 driver 声明并验证其取消安全性时才能作为本地终止证据。

### 7.5 本地收尾与远端 Unknown

Finished 的必要条件：

~~~text
owned_local_work(run) == 0
and nonterminal_child_runs(run) == 0
and pending_required_commits(run) == 0
and input_waits(run) are terminal
and accepted_inputs(run) each have Applied or NotApplied receipt
and terminal_decision is committed
~~~

资源所属的长期后台任务不计入某个 Run 的本地工作集合，但受根域监督。

远端操作可能在本地取消后仍执行。driver 结束了本地任务并保存 Unknown 观察后，该 Work 的本地生命周期可以 Settled，Run 可以 Finished(Interrupted, unresolved_external = ...)。这种结果不能被标成“全部外部操作已停止”。

Unknown 操作的资源/冲突凭据继续由根监督者和 Journal 拥有。默认阻止对同一受影响冲突域的重发或冲突写入，允许 driver 明确声明的安全独立操作。不能把整个 Agent 永久挂起，也不能无条件释放所有冲突约束。

晚到核实结果追加 Reconciled 事实。下一 Run 在明确上下文边界观察它，模型此前看到的 Unknown 不被静默替换；旧 Run 的终止原因不改变。

### 7.6 停止期间新输入、恢复和故障

- Active 时默认输入成为当前 Run 的 steer；显式新任务可以成为 Queued Run。Draining 未结束时新 Run 不得开始，旧 Run 的定向 steer 返回关闭状态。
- 本地工作已经结束但存在 Unknown 时，下一 Run 可在其冲突约束下启动，并先获得相关未知事实。
- 取消本身不触发上下文恢复 Agent、不算模型重试次数。
- 停止过程中真实的清理失败记录在收尾报告里，保留最初终止意图。
- 上下文压缩/恢复是有预算、可取消的决策与子工作；停止后不得继续创建恢复 Agent。
- Agent.shutdown 在同一个准入边界拒绝新输入和派生；不能与新 start 形成两个所有者。

## 8. 父子 Agent 的实例继承

### 8.1 根域唯一对象池

~~~text
ToolPool_R : ToolId -> Arc<Tool>
View_a     : immutable map of published names -> ToolId

fork(parent, options):
    child.pool = parent.pool
    child.view = snapshot(parent.view)
    child.authority = delegated(parent.authority, options.restrictions)
    child.scope_id = fresh()

for every inherited ToolId t:
    Arc::ptr_eq(resolve(parent_snapshot, t), resolve(child, t)) == true
~~~

ToolId 由根域规范注册过程建立，不能用可变展示名称代替。工具实现对象不可 Clone 成新实例，只有 Arc 引用可复制。子级不会创建自己的独立 ToolPool。

默认继承父级派生时的完整视图。产品明确要求的限制可以缩小视图/授权；限制不允许通过重新创建工具实现。模型不支持某个能力时，模型声明编译器返回 unavailable 原因，不能把“模型暂时不能调用”解释成没有继承工具对象。

首次动态加载同一能力也只能由根对象池进行原子登记，竞争者取得同一个对象。ToolId/契约已存在时不能另建同名实例替换；配置或 schema 不兼容需要明确的新对象身份或安全重建根域。

### 8.2 唯一派生入口

~~~rust,ignore
let child = parent_run.spawn_child(ChildSpec {
    instructions,
    model_override,
    limits,
    restrictions,      // 默认完整继承；只能缩小授权
}).await?;
~~~

ChildSpec 不接受 ToolFactory、工具配置重建器、替代 ToolPool 或外部伪造父 Scope。宿主创建根 Agent 可以装配工具，子级创建只能使用实际 parent_run 派生。

派生是一次受控动作：

1. 确认父 Run 仍可准入，父域未关闭，授权/深度/容量允许。
2. 取得派生预算，原子登记父子关系并捕获父级视图。
3. 建立子身份、子上下文及独立 Journal 权限范围；提交子运行接受事实。
4. 再次检查父准入并启动子执行；父已停止则子 Run 进入取消收尾，不发模型请求。
5. 父工作监督图在子级真正启动前已拥有它，不存在“spawn 了但尚未记入父级”的窗口。

创建子日志/Journal 也可能失败或超时。失败释放尚未使用的配额；已经取得提交许可的准备工作必须记录真实结局。父停止不能漏掉还处于 Preparing 的子级。

### 8.3 两棵关系各回答一个问题

| 关系 | 所有权 | 取消含义 |
| --- | --- | --- |
| Agent/ToolScope 关系 | 视图、授权、工具实例和资源使用 | 关闭 Agent 分支撤销该分支的后续使用 |
| Run/ChildRun 关系 | 一次任务产生的工作和派生预算 | 停止父 Run 取消它产生的整棵结构化子运行树 |

二者不能合并成一个永久 CancellationToken：根 Agent 连续执行多个 Run，上一轮停止不能污染下一轮；同一工具资源也可能服务多个运行中的分支。

缺省子 Agent 受创建它的父 Run 拥有，可以在该父 Run 内进行多次子执行，但不能在父 Run 收尾后继续工作。一次性 subagent 工具只是 spawn、wait、close-child 的便利组合。

后台 Agent 如果需要跨父 Run 存活，应由宿主显式创建独立根 Agent，或在将来引入具有原子责任转移的独立任务 API。不得通过丢弃 ChildHandle、裸 spawn 或取消父级等待实现脱离。

父级等待子级时没有持有子级需要的资源租约、冲突锁或 I/O permit。子 Run 的结果与关闭失败都进入父监督报告，不能返回结果后忽略清理失败。

### 8.4 共享与隔离

| 内容 | 父子关系 |
| --- | --- |
| Tool、ToolExecutor 的 Arc 实例 | 同一个 |
| ResourceSlot 与真实共享资源 | 同一个根所有者；租约与代次明确 |
| 工具可见视图 | 派生时共享不可变快照，之后各分支独立更新 |
| 权限撤销 | 通过授权谱系约束受影响后代，不能靠重新 load 绕过 |
| Agent/Run/Work 身份 | 独立 |
| Conversation、私有工件、用户输入等待 | 独立 |
| 调用参数、取消令牌、工作目录等调用上下文 | 每次调用独立 |
| 根预算 | 共享，并可施加更小的子预算 |
| 根资源关闭权 | 只有根所有者拥有 |

工具不能把当前 AgentId、RunId、用户问题、计划或工作目录作为共享执行器内部可变字段。它们通过每次 InvocationContext 显式传入。

资源是共享还是按 Scope 分区，由资源契约决定。例如同一个终端管理器可以按实际调用者区分终端会话；它仍是同一个管理器实例，不需要复制工具集合。

### 8.5 视图、撤销与资源代次

普通 hide 只影响该 Scope 的后续模型声明。它不会取消已绑定的工作，也不会撤销兄弟 Scope。revoke 是实时授权变更，在实际 I/O 准入点重新检查，并按策略取消受影响在途工作。

资源重连可产生新 generation，Tool 的 Arc 保持不变。调用租约固定到具体 generation；不能在调用中途把底层连接换掉。旧代次存在租约或未确认副作用时不能无条件重连/重发。

环境选择同理：工具实例可持有一个宿主 EnvironmentResolver；每次 Invocation 固定选中的默认环境。切换 Python 默认环境影响后续调用，不重建父子工具，也不改变已启动进程的解释器。

## 9. Resource 生命周期与根关闭

### 9.1 状态与取消归属

~~~text
Dormant -> Starting -> Ready -> Draining -> Closed
                  \-> StartFailed
~~~

每个 ResourceSlot 拥有一个根域关联的启动控制器。StartContext 的取消来自该控制器，不能临时创建永远无人取消的 token。

个别 Run 取消等待不取消其他等待者共享的 start；根域关闭会取消资源启动并等待其真实结束。启动函数在取消/失败前取得的部分分配必须由 driver 回收；如果它最后仍返回成功资源值，根监督者立即进入其关闭流程。

关闭顺序：

1. 原子关闭根输入/派生/执行准入，所有资源拒绝新租约。
2. 停止所有 Run 和资源启动，向 driver 发出各自支持的取消。
3. 等待已经拥有的本地工作与提交结束；未结束工作继续持有租约。
4. 对没有活动租约的每个成功代次执行一次 close。
5. 记录 close 的真实结果、保存最终监督报告，最后关闭 Journal。

根 shutdown 使用宿主给定的同一个绝对 deadline，锁等待、工作收尾、提交和 close 不分别追加五秒。资源 close 开始后由监督者拥有，不因某个等待者超时而重复调用。

close 返回 Err 只表示关闭尝试已经返回，不证明外部分配已经释放。默认保留失败凭据并进入 Quarantined；只有 driver 明确提供安全重试/核实或宿主完成责任接管后才能释放相应根责任。

### 9.2 关闭报告

~~~rust,ignore
struct ShutdownReport {
    local_state: LocalShutdownState, // Closed 或 Draining/Quarantined
    active_work: Vec<WorkRef>,
    pending_commits: Vec<CommitRef>,
    resource_failures: Vec<ResourceFailure>,
    unresolved_external: Vec<ExternalEffectRef>,
}
~~~

“干净关闭”要求本地工作、提交和资源清理均确认结束，且没有未处理的外部责任。Closed 只描述本地生命周期；报告含 Unknown 时，产品不能显示“所有外部操作已停止”。

如果本地已关闭但仍有远端 Unknown，核实凭据与冲突限制先可靠移交 Journal/宿主，再释放内存所有权。新实例装载这些限制。责任未完成交接则仍是不完整关闭。

只要仍有本地活动工作、未完成提交或资源关闭，就保留根身份、任务句柄和写入许可。超时不从索引删除，不自动再创建同一根。后续 wait/shutdown 查询加入同一个关闭过程。

### 9.3 持久进程的明确归属

每份会继续运行的本地任务都要在启动前明确归属 Run 或 Resource：

- execute_script 默认属于 Run，返回后不保留进程。
- terminal 等明确声明持久语义的能力，可以将进程登记为 Agent/根资源拥有；停止 Run 结束当前交互等待，长期进程仍可保留。
- agent 分支关闭时清理该分支拥有的长期进程；根关闭时清理所有资源。
- 工具不能仅靠返回一个 PID 或执行 tokio::spawn 就把工作变成长期资源。

界面和工具说明展示归属，不能用同一个“停止”按钮同时暗示“中断本轮”和“销毁所有会话资源”。

## 10. 模型计划、重试与上下文应用

### 10.1 固定计划

每个 Step 固定：

- ContextVersion 和该版本的 SDK 上下文投影。
- 已采用用户输入的 input_watermark，以及没有更高待处理输入的准入条件。
- ModelBinding、有效模型能力、生成选项与 provider 配置。
- 从当前 ToolScope 编译的声明、客户端绑定、provider 能力和不可用原因。
- 预算、调用顺序、输入/输出契约以及来源。

声明名只在该计划内解析，不能在返回时按全局同名工具重新查找。BoundCall 持有同一个 Arc<Tool>，保留 SDK 调用身份和该次出现位置。

已接受的 steer 使旧 Step 不再具备新增工作资格；input_watermark 检查与准入在同一短控制边界完成。它不撤销已经发生的副作用，也不改变原始响应。被冻结的未准入调用返回有来源的 NotDispatched(SupersededByInput)；已经准入的调用保存真实结局，按协议完成原调用/结果关联后再采用用户消息。

完整响应通过协议、参数、权限和预算检查后才产生执行资格。provider 托管工具的工作属于模型 attempt，只有可验证的客户端调用才进入本地工具调度。

### 10.2 模型观察与重试

完整响应由 SDK 正常折叠；取消/断线时取 SDK 提供的部分结果。文本增量只做预览，不手动拼装一条会掩盖原生控制信息的 assistant 消息。

模型取消后保存来源、partial、实际用量、request/operation 凭据和外部认识。只有能证明安全时才能重试；已发生流片段、provider 托管操作或未知远端执行时不能仅凭网络 retryable 标签重放。

SDK/HTTP 隐式重试必须关闭或纳入 attempt 监督与预算，不能绕过上述判定。模型自身的正常 provider continuation 是新的受监督 attempt，仍受停止准入限制。

每次重试和 provider continuation 前都检查 inbox。新 steer 待处理时先完成旧 attempt 的记录并进入输入采用流程，不能用原冻结请求重试来跳过它。重新规划不是“相同请求的安全重试”，也不重置任务总预算。

### 10.3 原始观察与模型已见上下文

WorkRecorder 保存真实观察；控制器在明确边界将观察按 Step 顺序应用到上下文，并提交 ObservedReceipt。二者分别拥有真实结果和模型视角，不重复维护两份可任意覆盖的历史。

工具输出是内容；压缩、Reset、附加上下文等是有权限的 typed 提议。提议绑定 Run、Step、Branch 和操作键，控制器验证后以同一事务保存上下文变更及回执。

Reset 前已开始的工作先收尾；其后的旧分支未准入工作记录 NotDispatched。旧分支结果留在审计，新分支不能接收旧动作。重复投递只取得原回执。

旧 Run 的晚到观察不会自动进入新 Run。核实 Unknown 后，在下次安全边界附加“此前操作已核实”的带来源事实，不能修改模型已经作出决策的原输入。

### 10.4 人机交互与恢复策略

AwaitInput 通过 Journal 建立输入请求及对应 Run，暂停期间不占 I/O permit。回答必须绑定请求身份和版本；停止、过期、重复、已结束 Run 的回答有确定拒绝结果。

普通 steer 保持 user 消息角色，不变成系统指令、AgentDefinition 修改或无来源的工具结果。它可以使当前问题因 Superseded 关闭，由下一 Step 判断新信息；不会擅自为旧表单编造答案。

上下文恢复属于 AgentPolicy 的显式决策。需要恢复 Agent 时使用同一个 spawn_child 入口和同一批工具实例，可额外收窄权限。停止、Journal 故障和业务拒绝不能误触发恢复。

压缩不删除原始观察，只切换有来源关系的新上下文分支。产品计划更新、数据库读模型和 UI 横幅都由宿主投影，不成为内核状态机里的特定工具名分支。

## 11. 崩溃恢复与重开

重开按已有事实恢复执行认识，不恢复已经不存在的内存指针：

1. 宿主取得独占 Journal 写入许可及新的 Runtime/Boot 身份。
2. 装载已提交上下文、队列、Run、冻结计划、工作观察与 Unknown 凭据。
3. 未准入的工作标为 NotDispatched；有执行意图但没有可靠结果的工作保守记为 Unknown。
4. 已记录观察但未应用上下文的工作，可按原操作键恢复应用，不能重新执行工具。
   同样恢复 InputId 的应用回执；已经 Applied 的输入不追加第二遍，已接受未采用的输入不被快照或压缩丢弃。
5. 旧进程中的非终态 Run 若没有已提交 EndIntent，则记录 Interrupted(ProcessLost)；已有意图则保留，只恢复收尾与结果记录，并附 ProcessLost 证据。缺失的必要工作归 Unknown，不为补齐它重新发模型/工具请求，也不据此伪造正常 Completed。
6. 旧 boot 的本地工作不被假装恢复成运行中的 future；需要证明本地进程退出或对遗留进程执行独立回收/隔离。
7. 根工具在新域只装配一次，恢复父子视图继续满足同域实例共享。
8. 完成恢复和责任接管后，才发布可接受新输入的 AgentHandle。

Run 因 ProcessLost 最终中断时，尚未采用的 steer 以 NotApplied(ProcessLost) 保留，等待宿主明确重新提交/继续的决定；不能因为收件箱有消息就自动重开旧任务或把它换投给排队任务。

新进程不能仅因“旧 owner 不在线”就宣称远端未执行。Unknown 的核实由 driver 的显式能力完成；不可核实操作需要宿主处理，不能自动重新发送。

Journal 打开失败、版本不支持、历史损坏均明确失败，不当作新建空会话。界面仍可以通过宿主查询存储故障和历史，不要求 Agent 成功启动才能查看旧数据。

## 12. Dolores 的落地边界

### 12.1 模块布局

这是依赖边界建议，不要求为每个模块创建新 crate。

~~~text
crates/dolores-core/src/
  agent/
    definition.rs       # 配置、输入与纯决策策略
    engine.rs           # 状态转换与执行资格
    state.rs            # Run/Work 事实、终止原因与版本
    ports.rs            # 模型、Journal、收窄句柄契约
    handle.rs           # AgentHandle / RunHandle
  runtime/
    controller.rs       # 唯一上下文写入者
    supervisor.rs       # Work、停止闩锁与结构化后代
    shutdown.rs         # 根资源与责任交接
  tools/
    tool.rs             # 不可变工具能力
    scope.rs            # 共享对象、局部视图和权限
    resource.rs         # 槽位、代次、租约和受监督启动

crates/dolores-infra/src/
  agent/
    model.rs            # Rig 具体 adapter 与能力编译
    journal.rs          # SQLite Journal、快照/codec
  tools/                # 本地、MCP、terminal 等 driver
  execution/            # 通用进程树与解释器
  store/                # 具体数据库事务和查询

crates/dolores-server/src/application/
  agents.rs             # Session ↔ Agent 映射与授权命令
  sessions.rs           # 产品会话/项目/配置用例
  observations.rs       # 运行事件到通知和查询的投影

apps/
  sidecar/              # 启动 server lib、窗口、托盘与退出
  ...                   # 后续 CLI/headless 宿主
~~~

产品 SessionActor 可以承担命令入口、元数据或会话目录职责；它不能与内核 Agent 控制器同时持有执行上下文写入权。原 SessionActor 的执行控制部分应并入内核，产品部分移到 server；不保留两层重复的运行邮箱和状态机。

### 12.2 宿主适配

| 当前业务 | 最终位置 |
| --- | --- |
| 数据库打开、迁移、读模型 | infra Store / Journal adapter |
| 项目、Session、模型配置和环境默认值 | server 用例与 infra resolver |
| 输入附件、技能、工作区规则 | 宿主准备器及受监督上下文输入 |
| 会话历史可靠记录 | Journal；内核只提交 typed 事实 |
| WebSocket、轻量失效通知和重连 | Journal/outbox 与宿主观察 adapter |
| 用户输入表单、计划横幅、运行图标 | 宿主查询投影 |
| 重试、Run 停止、父子监督 | 内核统一机制 |
| 一次性脚本进程终止 | execution driver，接受内核 Work 控制 |
| MCP 请求取消/核实 | MCP driver，不关闭整个共享连接代替 |
| 资源启动与最终关闭 | 根 Runtime 与 Resource driver |
| 安装器任务 | 独立宿主任务域，可复用底层执行设施，不放进 AgentEngine |

完整 SQLite 用例中，新任务输入、Queued Run、产品命令回执与 outbox 同事务提交；steer 的输入与原 Run 归属、命令回执及 outbox 同事务提交。采用时 SDK 上下文变更与逐条 InputId 回执原子保存。Agent 的 Started/Finished 由真实执行事实投影，不根据某个 Result 是否为 Ok 猜测。

### 12.3 HTTP 与界面语义

接口使用明确身份，具体路由可在实施时确定：

- start 接受 CommandKey 并返回 AgentId、RunId、接受回执及当前状态。
- steer 接受固定 RunId、CommandKey 和内容/工件引用，返回 InputReceipt；可独立查询 Applied/NotApplied。
- stop 指定 RunId；应用可提供“当前 Run”便利入口，但先解析并返回实际目标 RunId。
- Agent 关闭使用独立操作，不能与停止一次 Run 混用。
- 查询返回 RunState、stage、终止意图、收尾数量、未确认外部效果、inbox/输入回执和 revision。
- 通知只广播身份、类别和版本，客户端收到后查询。
- 前端展示 Queued、Running、Stopping/Finalizing、Interrupted、Completed、Failed、Limited。
- stop API 返回 AcceptedLocal 时仍显示 Stopping；不能提前移除 Agent 或允许重复启动同一活跃 Run。
- Active 时输入框和发送按钮保持可用，发送默认补充当前 Run；停止有独立按钮，不再以 busy 将发送按钮替换到无法发消息。
- 已接受的补充消息立即显示在时间线，只保留同一 InputId 对应的一个项目，并标明待采用、等待当前工作或已采用；后端采用后不再复制一条 user 消息。
- 显式队列入口与普通补充发送区分；关闭竞争导致 RunClosing 时保留输入草稿，提供明确新任务发送动作。

同一 Run 的模型阶段、工具阶段、等待输入阶段均产生一致的 Interrupted 语义。取消不会设置普通失败横幅，也不会被完成事件清除成成功。

## 13. 并发顺序与复杂度检查

### 13.1 关键线性化点

| 竞争 | 决定边界 |
| --- | --- |
| 两次相同 start | Journal 的 CommandKey 判重与输入接受事务 |
| start 与 shutdown | 根准入闩锁及接受提交的责任登记 |
| stop 与工作派发 | 同一个 RunControl 准入边界 |
| stop 与完成 | EndIntent 的一次性选择，完成也先关闭准入 |
| stop 与 spawn_child | 父工作图登记、派生预算和最终准入 |
| steer 与旧 Step 新派发 | 输入接纳预留/inbox 水位与最终准入共用短控制边界 |
| steer 与正常完成 | 有接纳预留/待采用输入时不能选 Completed；完成先胜出则明确拒绝输入 |
| 两端补充消息/重复发送 | Journal 提交顺序、CommandKey 判重及 InputId 应用回执 |
| 两个资源启动者 | ResourceSlot 从 Dormant 到 Starting 的唯一转换 |
| 两个关闭等待者 | supervisor 持有的唯一 close 工作 |
| 旧结果与新上下文 | Agent 控制器对来源/分支/版本及观察回执的提交 |
| 重开与旧写入者 | Journal 独占所有权/fence，保留旧 Work 的收窄结算能力 |

短临界区只提交身份、状态和所有权；不得跨 await。已接纳的异步提交由持有责任的 worker 完成，外部等待超时不释放它的写入许可。

### 13.2 成本

设根工具数为 T、某个视图可见工具数为 V、活动 Work 数为 W、活动子 Run 数为 C：

- 工具实现/资源定义按根域存储一次，空间与 T 及真实资源数量相关，不随每个子级复制。
- fork 共享不可变视图与对象池，基础操作为常数级；选择持久映射或写时复制实现时，首次局部修改可能与 V 相关，必须实测，不能声称所有操作均为 O(1)。
- 请求声明生成至少为 O(V)，受 SDK/schema 编码成本影响；模型请求本来就需要发布这些声明。
- 停止入口设置闩锁为常数级；传播与收尾至少与 W + C 相关，不能承诺整棵树同步瞬间停止。
- 根清理与真实工作/资源规模相关；时间上限只约束等待与终止尝试，不能证明不可控远端一定停止。
- Journal 恢复可通过快照和增量事实减少读取；不要求每次 Run 重放整个产品数据库。
- 补充消息的接纳不与当前工具耗时绑定；采用成本与选中前缀的内容量相关。inbox 有界，采用批次不丢失单条身份和顺序。

不为降低 fork 成本省略完整继承，也不为停止响应快而隐藏尚未收尾的工作。

## 14. 场景推演与反例

| 场景 | 正确顺序与可观察结果 |
| --- | --- |
| 点击停止时模型尚未返回任何数据 | 关闭准入 → 取消 attempt → 保存无响应/Unknown 证据 → Interrupted |
| 模型已经输出部分内容 | SDK partial 归档，预览被已保存内容取代；不执行未定稿工具调用 |
| 工具正在写文件 | 取消该 Work，等待 driver 返回或终止；仍在运行则 Stopping，不放行同 Agent 下一 Run |
| MCP 取消无确认 | 本地工作收尾后记录 Unknown；Run 为 Interrupted，相关冲突仍受约束 |
| 一个脚本启动多个后代进程 | 终止拥有的进程树、reap、排空日志、保存结局，再结束 Run |
| terminal 已创建持久服务 | 当前交互结束，已明确登记的长期服务归资源拥有；根关闭负责终止 |
| 停止时正重载上下文 | 活跃历史编辑被拒绝或排队；停止闩锁不经过编辑/提交邮箱 |
| 停止请求晚于模型完成 | 同一 EndIntent 决定胜者；不能同时广播完成和中断 |
| 父级正在创建子级时停止 | 准入前子级不执行，准入后子级已经在监督图内并收到取消 |
| 停止子级，兄弟仍使用 MCP | 仅子 Run/调用取消，共享连接与兄弟租约继续有效 |
| 取消一个等待资源启动的 Run | 取消这个等待者，共享 start 由根域继续监督 |
| 根关闭时资源仍在启动 | 启动令牌被取消；晚到成功资源被同一 owner 关闭一次 |
| 观察器永久阻塞 | 观察通道溢出/重同步，不影响停止和可靠事实 |
| COMMIT 成功但响应丢失 | 同 CommitKey 查原回执，不再执行工具 |
| 工具返回但保存结果失败 | Recording 阶段保留观察与责任，不发布 Finished |
| 用户停止后立即发送新输入 | 新 Run 排队；旧 Run 本地收尾后才消费 |
| 旧 Run 结果晚于下一 Run | 归旧 Work 审计，在新上下文边界显式观察，不改新 Run 状态 |
| 进程在派发边界崩溃 | 无派发证据则 NotDispatched；已持久意图且结果缺失则 Unknown |
| 更换默认 Python 环境 | 后续调用固定新默认环境；工具 Arc 不变，已启动进程不变 |
| 模型长时间输出时发送补充 | 立即接受；旧 attempt 记录并被取代，新 Step 带消息继续同一 Run |
| 旧批次第二个工具尚未启动时修改要求 | 冻结旧 Step 准入，第二个调用记录 NotDispatched，不再照旧修改文件 |
| PC 和手机同时补充 | 按提交顺序采用一次，沿用相同 RunId；不靠客户端时间戳排序 |
| 工具无法安全取消 | 用户消息已显示且可靠保存，采用等待该次工作安全收尾，无需等待整个任务结束 |
| 接受消息与最终回答竞争 | 消息先获得接纳预留则继续任务；完成先选定意图则返回 RunClosing |
| 补充已接受但停止/崩溃先发生 | 输入明确为 NotApplied，保留内容；不丢失、不偷偷转成新任务 |
| 移动到其他宿主或更换数据库 | 宿主更换端口，内核及停止/继承规则不变 |

需要主动排除的设计反例：

1. 将整轮执行放在 actor 的 receive 分支中等待：控制通道无法处理停止。
2. 将 Result::Ok 一律映射为 Completed：StopRequested 被误报成功。
3. 将取消等待等同于工具终止：旧工作继续产生副作用或阻塞下一轮。
4. 在子级 factory 中按配置创建工具：同名工具具有不同实例和资源。
5. 取消子级时关闭共享连接：破坏父级和兄弟的实际使用。
6. 每个等待者自己决定启动/关闭资源：并发构造和重复 close。
7. 异步 on_event 负责保存数据：观察者掉线导致执行事实丢失。
8. 提交超时后换键重试：同一命令/效果发生两次。
9. 超时删除根索引后再重开：两个活跃写入者和资源所有者并存。
10. 用永久 Scope token 表达每次用户停止：下一 Run 从出生起就已取消。
11. 运行中所有消息都进入新 Run 队列：只能等任务结束，无法中途纠正。
12. 直接向在途请求的历史追加消息：冻结计划与实际执行依据不一致。
13. 接受补充后仍派发旧 Step 后续写操作，或者先 Completed 再发现未采用输入。
14. 压缩/重试/重连使同一 InputId 重复加入上下文，或使原 Run 的消息流入下一 Run。

## 15. 验证方案与通过标准

### 15.1 设计层验证

实施前先按最小有限模型探索 stop、派发、完成、子级登记与收尾的交错，并加入主动删除约束的负对照。有限探索用于发现反例，不宣称证明无限并发系统或实际 Rust 代码。

当前 [有限状态实验](experiments/agent-runtime/README.md) 覆盖五个独立正向模型，共探索 1,026 个可达状态、2,605 条迁移，八个负对照全部找到反例。新增模型覆盖在途工作期间接受两条输入、输入栅栏、计划水位、采用回执及完成/停止竞争；仍不覆盖完整 Journal、真实协议、资源关闭或组合系统的活性。

应验证：

- 停止后不能增加准入集合。
- Finished 时没有该 Run 拥有的本地活动工作或必要提交。
- 子级在实际开始前已经有父监督责任。
- 终止意图至多一个，重试等待不改变它。
- fork 的规范工具映射相同，对象身份由构造保证。
- 去掉任一关键闩锁、登记边界或收尾条件时，应能找到对应反例。
- 正在执行模型工作时仍能接受 steer；有接纳预留或待采用消息时不能派发旧计划或正常完成；同一 InputId 不重复应用。

### 15.2 内核与端口契约测试

使用内存 Journal、可控模型/工具、虚拟时钟，不需要 Dolores 数据库即可运行：

| 验收组 | 必须覆盖 |
| --- | --- |
| 生命周期 | Queued 取消、全部 Active stage 停止、Draining 期间新输入、下一 Run 独立令牌 |
| 控制响应 | 资源/模型/提交阻塞时 request_stop 仍可执行；普通命令不占住停止入口 |
| 终态竞争 | 完成/停止/失败/预算所有交错，只产生一个终止意图和一次最终记录 |
| 工作监督 | 观察者 drop、handler panic、进程树终止、非取消安全工作与 deadline |
| 父子结构 | 创建前/创建中/执行中停止、孙级传播、容量/深度、父等待不占子额度 |
| 实例继承 | 多层 Arc::ptr_eq、首次并发加载、父子实际共享一次资源启动 |
| 隔离 | 私有上下文和每次调用身份独立；停止子级不影响兄弟 |
| 资源 | 共享 start、根取消启动、晚到成功、一次 close、close 失败与重复等待 |
| Journal | 失败/未知提交/重复提交、旧 writer fence、worker 独立结算、结果与应用回执 |
| 观察 | 慢订阅者、有界缓冲、丢失/重连、版本拒绝、旁观者异常不阻断执行 |
| 运行中输入 | 模型/工具/用户等待/恢复各阶段的 steer 接受不等任务结束；正常完成竞争与旧 Step 水位检查 |
| 输入一致性 | 两端顺序、重复命令、连续前缀、附件准备、提交未知、Applied/NotApplied、压缩和崩溃恢复 |

可取消 driver 应证明本地终止；远端 driver 至少证明取消请求/凭据及 Unknown 分支正确。接口符合 trait 不等于符合终止契约。

### 15.3 真实适配器与产品验收

- SQLite：真实事务、掉线回执、进程崩溃、重开及 outbox，不用 mock 提交器代替。
- Rig/provider：真实编解码夹具，完整/部分响应、原生能力、continuation、取消与隐藏重试。
- MCP：stdio、Streamable HTTP、旧 SSE 的请求取消、无确认、连接复用及资源关闭。
- 脚本：Brush/Python/PowerShell 等实际执行，跨进程取消和平台进程树，Windows 单独验收。
- 多端：PC 发起、手机停止、另一客户端重连，读取同一 Run 和版本，关闭客户端不停止任务。
- 运行中补充：PC 发起长任务，手机在模型输出或工具执行中直接发送消息；相同 Run 采用该消息并调整后续计划，时间线无重复，发送按钮持续可用。
- UI：三种执行阶段停止都显示 Interrupted；正在清理时显示 Stopping，不能误报失败或完成。
- 零产品依赖：MemoryJournal + fake model + typed 本地工具在纯内核测试宿主运行，core 依赖树不包含产品设施。

只有设计不变量、端口契约测试、真实 adapter 与产品路径均通过，才可声称生产重构完成。通过编译或单独通过停止 token 测试不足以验收。

### 15.4 对已发现停止缺陷的追踪

| 已检查的缺陷 | 新契约 | 必须保留的回归 |
| --- | --- | --- |
| 调用方停止等待后旧工具继续写入并持锁 | driver 取消契约、Draining、本地收尾与 Unknown 分离 | 停止返回接受回执后，实际工作未结束时不发布 Finished；MCP 请求取消接入 |
| ReloadContext 占住控制邮箱，停止误报不在运行 | 独立 RunControl、上下文版本命令、单一执行写入者 | 存储/历史变更阻塞时仍能关闭准入和传播取消 |
| 模型停止报 Failed、工具停止报 Completed | EndIntent + 收尾报告统一推导 RunOutcome | 全部 Active stage 的用户停止均为 Interrupted，Result::Ok 不再决定业务终态 |
| Resource start 使用无人取消的新 token | 根所有的启动控制器、共享启动与等待者分开 | 单等待者停止不伤共享启动；根关闭必须取消 start 并清理晚到成功资源 |

## 16. 实施顺序与删除条件

| 阶段 | 交付 | 完成条件 |
| --- | --- | --- |
| P1 契约收敛 | 身份、RunState、EndIntent、WorkObservation、Journal、运行中输入与继承入口 | 有限反例探索、纯内核骨架与 API 评审通过 |
| P2 单一执行内核 | AgentEngine、控制器、RunHandle、inbox 与 supervisor | 内存宿主完整模型/工具循环、steer/完成/停止竞争测试通过 |
| P3 工具与资源接入 | 规范对象池、Scope fork、资源启动/取消/关闭、driver 工作控制 | 指针相等、父子停止、进程树/MCP 契约通过 |
| P4 可靠记录适配 | SQLite Journal、产品事务投影、旧工作结算和恢复 | 真事务、故障注入、崩溃重开测试通过 |
| P5 产品切换 | server 装配、新 API、通知查询和 UI 状态 | 同一会话只有新运行时，桌面/手机验收通过 |
| P6 删除旧路径 | 移除旧 manager、重复执行循环、旧取消映射及 SQL 依赖 | 产品无旧入口、依赖检查和全部关键回归通过 |

阶段只安排验证次序，不改变最终模型。可以在独立测试宿主中并行构建新内核，不能让同一生产 Session 同时由两个运行时执行。

已有历史、工具配置和安装环境保留其数据价值；如需要迁移，使用显式导入/版本化迁移，不用旧内部接口限制目标。临时 adapter 必须列出消费者和删除阶段。

## 17. 已决定的取舍

- 每个 Agent 串行推进 Run，工具与结构化后代可并发；并行独立对话使用多个 Agent。
- 串行推进 Run 不限制用户发送消息；Active 时默认 steer 当前任务，显式新任务另行排队，采用始终经过安全边界与逐条回执。
- 工具实例归根域，子级完整继承同一对象；视图局部变化与授权撤销分开。
- 停止是固定 Run 的独立控制入口，普通配置/历史命令不能阻塞它。
- Run 必须经历收尾；local quiescence 与远端副作用知识分别表达。
- Agent 通过 Journal 抽象记录事实，宿主选择存储；观察回调不承担持久一致性。
- 现成 SDK 类型承载协议事实，仅为独立业务语义增加类型。
- 不提供可以任意访问内核可变状态的万能回调/上下文。
- 显式接管后台工作可以以后扩展，初期不开放隐式脱离父 Run 的后门。
- 新数据库、HTTP/CLI 宿主、解释器或 MCP transport 通过端口适配扩展，核心停止与继承规则继续成立。

本方案的合理性由上述不变量、失败边界、反例和验收来检验。后续证据若揭示更小且等价的模型，应修订方案；不能为了维护本文已经命名的类型而保留重复状态。

## 18. 实施记录（2026-10-28）

### 18.1 内核与宿主边界

实际实现保留一套 Agent/Run 控制器，没有继续保留旧 SessionActor、RunMachine 或执行邮箱。内核依赖 Rig 的 canonical 消息类型，通过端口装配模型、工具、输入规范化、策略和可靠记录；SQL、HTTP、会话目录、产品事件和资源实现仍由宿主提供。

| 位置 | 职责 |
| --- | --- |
| [core/agent/types.rs](../crates/dolores-core/src/agent/types.rs) | Run 状态、首个终止意图、回执、上下文快照、规范消息与限制 |
| [core/agent/ports.rs](../crates/dolores-core/src/agent/ports.rs) | ModelPort、ModelRequest、ToolPlan、ToolScope、InputPort 与冻结的 PreparedStep |
| [core/agent/runtime.rs](../crates/dolores-core/src/agent/runtime.rs) | Agent 的唯一所有者、任务排队、父子绑定和关闭监督 |
| [core/agent/control.rs](../crates/dolores-core/src/agent/control.rs) | RunHandle、停止入口、可靠 intake、输入栅栏及工作准入 |
| [core/agent/controller.rs](../crates/dolores-core/src/agent/controller.rs) | 唯一上下文写入者、模型/策略/工具工作、并发批次及实际收尾 |
| [core/agent/journal.rs](../crates/dolores-core/src/agent/journal.rs) | typed facts、幂等提交、恢复契约和可替换的内存实现 |
| [infra/agent/model_port/mod.rs](../crates/dolores-infra/src/agent/model_port/mod.rs) | Rig 请求编译、流式响应、provider 原生执行、本地/MCP 工具计划 |
| [infra/agent/journal.rs](../crates/dolores-infra/src/agent/journal.rs) | SQLite 写入租约、原子时间线与输入投影、非删除历史编辑 |
| [infra/agent/journal_recovery.rs](../crates/dolores-infra/src/agent/journal_recovery.rs) | 已结算未采用结果的恢复、失联工作的明确结算，不自动重放外部效果 |
| [infra/agent/journal_projection.rs](../crates/dolores-infra/src/agent/journal_projection.rs) | 可重试 outbox 投影与轻量失效通知 |
| [server/application/session.rs](../crates/dolores-server/src/application/session.rs) | 产品会话、幂等输入路由、固定 Run 停止和运行态查询 |

`RootBindings` 注入 `Arc<dyn ModelPort>`、`Arc<dyn InputPort>`、`Arc<dyn AgentJournal>`、`Arc<dyn AgentPolicy>` 和唯一拥有的 `Box<dyn ToolScope>`。内核不接触数据库、SessionStore、工具注册表或产品广播。宿主的首次装配也由内部任务持有并缓存结果；首位调用者取消等待后，后续调用仍加入同一份初始化，关闭入口覆盖尚在打开的根。

当前 API 为：

- `AgentRuntime::open_root` 装配 Agent；`AgentHandle::start` / `start_with_id` 启动新任务；`enqueue` 显式排队另一个任务。
- `RunHandle::steer` 为指定 Run 接受补充消息，返回可靠 `InputReceipt`；已采用、正在采用及尚在 inbox 的相同 CommandKey 都只采用一次。同 key 异参报冲突。
- `request_stop` 只同步提交本地终止意图；`stop_until` 和 `shutdown_until` 在给定 deadline 内观察实际收尾。Pending 保留 Run、任务句柄和资源所有权。
- `start_child` 绑定父 Work，校验不可伪造的工具域身份。宿主用父 Scope 的 `fork` 继承原有工具和资源实例；子级关闭只关闭自己的视图，根所有者关闭共享资源。
- `subscribe` 只返回拥有自身数据的状态快照。调用方不能通过持有 watch 借用阻塞停止发布；同步策略通过受监督的阻塞任务执行，停止仍等待该任务真实返回。

准入使用有界命令队列：每个 Run 最多 64 条尚未采用的输入（包括规范化/提交中与采用中），每个 Agent 最多 64 个未结束任务，满载时明确拒绝新命令并保留原回执的幂等查询。内存目录只缓存最近 64 个已结束 Run；调用方已经持有的旧 RunHandle 仍有效，持久化回执与 RunId 唯一性不依赖该缓存。旧输入在缓存淘汰后需要按 durable receipt 查询，不会重新执行。完成的 intake 任务句柄会随新准入回收。

### 18.2 提交、停止和途中消息

Run 入队、输入接受/采用/未采用、Step 固定计划、Work 派发意图与实际结果、上下文采用和最终结果分别记录为 facts。`commit` 回执未知时只按同一 key 查询/重试提交，不因此重新执行工具。每个 Step 在 IO 前冻结实际 SDK 请求和工具计划；计划保存上下文版本/输入水位、请求摘要与去重后的 SDK 选项引用，不在每一步重复存储完整历史。

SQLite 宿主使用每会话 OS 独占锁。`commits`、`inputs`、`request_manifests`、`context_checkpoint` 和 `outbox` 保存执行事实与必要索引；消息、资源引用和输入状态在同一事务中追加。观察与采用使用消息引用，实际工具证据另行保存。已被接受的提交与非删除历史编辑由内部任务持有，HTTP 调用方放弃等待不会释放写入责任。关闭后禁止新的写入，重复 key 仍可解析已有回执。

停止与输入准入共享短临界区。第一份 EndIntent 生效后不再接纳新工作，但已启动的模型、工具、策略、子 Run 和提交都必须结算。工具 dispatch 等实际 worker 返回；MCP 请求取消不被解释为远端效果已经停止，无法确认的结果保留 Unknown，并阻止域内盲目重试。资源启动令牌绑定根生命周期；根关闭会立即终止新的资源启动准入，并持续持有尚未退出的工作。

已返回工具的 `OutcomeUnknown` 是外部效果的知识状态，不是工具域的关闭状态。宿主在释放调用租约前保存 `external_outcome_unknown` 记录，内核结束当前 Run 并保留未知结果，禁止在该 Run 内自动重试。用户显式 Continue 创建下一 Run，复用原工具实例并获得之前的未知结果上下文，先查询相关外部状态。只有根关闭及其尚未完成的本地收尾会令整个工具域进入 Draining/Quarantined，不能因一个已结算的未知结果永久封锁父子 Agent。浏览器驱动返回 Unknown 前会关闭并等待仍可能执行脚本的页面；浏览器表达式支持 `await`，Promise 拒绝（包括 null/undefined）以已结算的页面错误返回。

途中输入先建立准入栅栏，再规范化和提交。只有新的可靠输入才使旧 Step 与其子分支失效；采用过程中使用单独水位判重。旧工具结果先结算，再追加新用户消息、编译新 Step；Run 身份、步数和预算不重置。普通补充消息会原子地使同 Run 的旧表单请求失效，迟到表单回答不能覆盖它。定向回答仍使用独立请求 API。

进程恢复以已确认 facts 重建上下文，未采用输入明确标注未采用；已结算但未投影的结果只修复一次。没有可确认结果的外部操作记为未知/中断，不自动再执行。旧产品数据库的读取与 UI 投影属于宿主，本轮没有将整个产品存储迁到另一份数据空间数据库。

### 18.3 产品接入与删除

服务端输入支持 CommandKey 和可选 RunId；当前 Active 时默认进入同一 Run。客户端明确携带 RunId 的请求不会被静默投递到下一任务。创建会话的 CommandKey 映射也与会话创建同事务保存，网络重试不会多建会话。停止请求必须携带具体 RunId。`get_agent_run` 和 `resolve_input` 提供运行态和可靠回执查询。

Sidecar 使用独立 Send / Stop 按钮，运行中可以继续发送；接受失败保留草稿，网络重试复用原 CommandKey。已接受但尚未采用、或最终未采用的消息显示相应状态。通知继续只传失效信息，连接完成后查询；API 响应与广播状态均按 Run 身份和单调终态应用，迟到通知不能重新打开已经结束的任务。

已删除旧 core `RunMachine` / `SessionActor`、infra 执行邮箱、异步 ConversationLogger 和不再被生产使用的旧执行 DTO。产品 `AgentManager` 只保留目录与装配职责，`ExecutionAgent` 只做宿主绑定和结果映射。原型单库 Store 及其事务/工件测试仍保留，它不拥有另一套生产 Agent 执行器。

### 18.4 验证与验收范围

可复现的自动化入口：

```bash
cargo test -p dolores-core --offline --lib
distrobox enter --name fedora-dev --no-tty -- cargo test -p dolores-infra -p dolores-server --offline
npm --prefix apps/sidecar test
npm --prefix apps/sidecar run check
npm --prefix apps/sidecar run build
(cd apps/sidecar && node --test tests/browser.test.mjs)
distrobox enter --name fedora-dev --no-tty -- cargo check -p dolores-sidecar --release --offline
python3 -B docs/experiments/agent-runtime/model.py
```

本机结果：core 21 项、infra 单元 269 项与存储集成 31 项、server 单元/集成 31 项通过；另有 1 项既有 infra 测试忽略。Sidecar 单元测试 106 项、浏览器测试 27 项通过，Svelte 检查 0 错误/0 警告，前端构建通过，Sidecar 与 TUI 的 Linux release 编译检查通过。有限状态实验仍为 1,026 个状态、2,605 条迁移和 8 个找到反例的负对照。

- [内核测试](../crates/dolores-core/src/agent/tests.rs)：停止/实际收尾、非合作工具、丢失等待者、未知提交、输入采用竞态、同 Run 预算、排队、并发与 barrier、慢策略、父子停止/继承/分支失效、完成与输入竞争、队列满载和终态缓存淘汰。
- [SQLite 测试](../crates/dolores-infra/src/agent/journal_tests.rs)：真实事务回滚、媒体失败、输入只投影一次、排他租约、进程失联、已结算未采用恢复、非删除历史编辑、表单与补充消息 CAS、关闭后写入拒绝。
- [产品服务测试](../crates/dolores-server/src/application/agent_runtime_tests.rs)：真实本地 SSE 模型接口、同任务途中发送、创建/发送重试、旧 Run 停止隔离、重载与停止竞态。
- [Rig 与宿主测试](../crates/dolores-infra/src/agent/execution/protocol_tests.rs)：provider 原生/本地工具混合、wire 名称与实例映射、部分响应禁止盲重试，以及 SQLite 阻塞期间首次初始化等待者取消后重新加入。
- [界面测试](../apps/sidecar/tests/browser.test.mjs) 及状态单元测试：途中发送和独立停止、关闭时保留草稿、网络失败复用 key、迟到通知与旧响应不能回退运行态。

本轮 Linux 自动化验证不等于 Windows 原生进程树或手机同时在线的实机验收。有限状态实验继续作为设计反例检查，不是 Rust 实现或完整系统活性的形式化证明；第 15.3 节的平台与产品实机验收仍需后续完成。


2026-10-29：统一响应、交错推理和结算边界已收紧，当前约束、模块与验证见 [统一模型响应与交错推理](interleaved-reasoning.md)。ModelObservation 以有序消息为唯一来源；宿主策略只约束执行，不再重写模型协议决策。


### 结束判定的三个层次（2026-10-29）

1. **模型回合**：`ModelObservation` 只接受结束原因与决策一致的助手消息。`Stop` 对应完成或 provider 续接，`ToolUse` 对应非空客户端调用，`Length` 对应受限；缺失终止标记、`Aborted`、`Error` 和互相矛盾的组合不能构造成正常模型观察。反序列化采用相同校验。纯 reasoning 不构成工具指令。
2. **会话回复**：宿主 `ReplyPolicy::Visible` 要求完成回合含有 Sidecar 能呈现的非空白回复。空回合、纯空白和仅 reasoning 保留原始记录，Run 以可恢复的 `empty_reply` 失败结束，不自动重放请求、不进入最终回答索引。未通过策略且没有客户端调用的提议不加入执行上下文；恢复以策略工作的持久化确认决定是否采用。包含客户端调用的回合仍关联禁止执行的结果，保持调用与反馈闭合。其他宿主可显式使用 `SilentAllowed`；通用 Core 不预设文本界面需求。
3. **Run 收尾**：`intent` 只记录停止调度的原因。`RunOutcome::resolution()` 是唯一的实际终态判定；未知外部结果、清理错误和已声明失败均不能得到成功结果。宿主返回值、即时事件、恢复后的查询以及最终回答索引共同使用这个判定，禁止各自附加完成条件。

会话 SQLite 时间线查询在同一个读事务中读取最新 Run 的持久化结果，返回 `run: { runId, resolution }`；`resolution: null` 表示尚未结算。客户端收到广播后主动重查，将消息和 Run 结果一并应用。Continue 依据持久化的失败、中断或受限终态显示；消息的 `is_end`、列表最后一项类型和内存错误缓存不再决定能否继续。新 Run 的即时通知可以立即进入忙碌状态，同 Run 的旧运行通知不能覆盖已持久化的终态。
