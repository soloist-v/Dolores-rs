# Dolores 目标架构与整体重构方案

日期：2026-10-21，更新于 2026-10-29。状态：分阶段实施中；Agent 执行链已切换到新内核，对话存储目标已由 [会话日志方案](conversation-storage-redesign.md) 更新。历史存储批次见 [实施记录](dolores-target-implementation.md)，执行链进度见 [Agent 实施记录](agent-runtime-redesign.md#18-实施记录2026-10-28)。

本文是本轮重构的主方案。它吸收 [Rig 类型复审](rig-045-type-model-review.md) 和 [统一工具运行时](unified-tool-runtime-design.md) 的证据，但不以其中的类型、模块或数据库结构为前提；有冲突时以本文为准。旧文档的实现记录仍用于说明已经发生的工作，不代表新目标已经实现。

2026-10-28 补充：[Agent 执行内核重构方案](agent-runtime-redesign.md) 是 Agent 抽象边界、Run 停止/收尾、工作监督与父子工具实例继承的最新主方案；这些范围有冲突时以新方案为准。内核与产品调用链已切换，实际 API 和验证范围见其第 18 节。本文其余存储、模型协议与多端一致性目标继续有效。

2026-10-29 补充：[会话对话日志与存储重构方案](conversation-storage-redesign.md) 是对话持久化的最新主方案：一个会话一个 SQLite、一行一条完整消息、时序追加、epoch 区分上下文、工具图标等信息独立保存。它替代本文 DataSpace 单库、通用 ContextBranch 存储图及相应产品迁移目标；单会话内事务、回执、outbox 和多端查询原则继续成立。新存储方案已实施并接入产品；旧单库原型及其专属 core 类型已删除，验收范围见新方案第 18 节。

2026-10-30 更新：[上下文与会话文件存储重构方案](context-and-conversation-files-refactor.md) 定义移除有状态上下文投影、完整保留当前上下文图片，以及资源文件化存储的新目标。该方案已实施；图片参与请求、无状态请求准备和资源物理存储以新方案及其第 8 节为准。

范围由最终目标决定：可以重建 core、基础设施、服务、存储协议和前端状态模型，也可以删除原有抽象。保留某个实现需要证明其边界合理，替换某个实现同样需要说明解决的语义问题。重构规模、已有代码量和暂时通过编译都不作为最终模型合理性的依据。

2026-10-30 后续设计：[Agent 通信、调度与生命周期重构方案](agent-communication-and-lifecycle-redesign.md) 定义统一 `agent` 工具、TaskScope、协作消息与 Steer 的区别、可唤醒等待及父子持续协作。该方案的生产路径已实施，相关生命周期和投递边界以新方案为准；实现落点及最新验收记录见该文第 17 节。

## 1. “完美状态”的明确含义

目标是一个语义自洽、概念最少、所有权明确、能够验证并能自然扩展的系统：

1. 每种事实有明确的写入者、生命周期和恢复方式。
2. 同一个概念只保留一套语义；不同概念不会因为字段恰好相似而混用。
3. 正常、取消、失败、重试、崩溃、重连和关闭遵守相同的所有权规则。
4. 普通工具使用简单，长期资源、子 agent 和 provider 能力通过组合接入。
5. 桌面与手机看到同一份可查询状态，连接数量和窗口状态不改变任务所有权。
6. 新 SDK、新 provider、HTTP/RPC 工具或新宿主接入时，已有身份、提交和生命周期约束继续成立。

验收由不变量、反例、真实协议夹具及端到端行为决定。出现新反例时重新审视模型，不用增加特殊分支维护旧结论。任何“必须保留”的抽象都要能说明：它拥有哪种独立语义，或排除了哪种非法状态。

### 1.1 必须保留的产品目标

- `dolores-server` 始终是 lib。可执行宿主位于 `apps`，当前由 Sidecar 启动和拥有服务。
- 收起到气泡或托盘不结束服务；退出宿主结束其服务。未来独立宿主可以使用相同库。
- PC 执行任务，手机和 PC 都可以查看及继续会话；某个 WebSocket 断开不取消任务。
- WebSocket 广播轻量通知，内容通过查询取得；每次连接先建立订阅再做首次查询。
- 子 agent 从实际父 agent 继承同一批工具实例，不能按配置重新装配一份同名工具。
- SDK 更新以新语义为依据重新审视模型，不让旧兼容结构决定目标类型。
- Node.js 环境保持明确列表和显式默认选择；初始没有默认环境，需要环境的操作在未选择时明确不可用。已有相对路径规则保留。

Svelte 和 Tauri 是否更换不是本次架构的先决条件。现有 Svelte 界面和 Tauri 宿主可以自然承接目标模型；不因允许大范围重构而重写与目标无关的基础库。

### 1.2 故障模型与保证边界

覆盖进程任意时刻退出、命令重复提交、客户端断线或迟到、查询响应乱序、启动/执行/关闭失败、数据库写入失败和外部结果未知。

持久提交依赖受支持的本地文件系统及数据库持久化约定；硬件损坏、磁盘永久不可写时不能声称数据已经保存。跨任意远端服务的副作用没有通用的 exactly-once 保证：本地记录相同的两个崩溃现场，远端可能分别执行过或没执行过。目标模型明确表达这种信息不足，只有获得幂等凭据或可核实结果后才给出更强保证。

## 2. 核心决策

| 决策 | 最终选择 | 原因 |
| --- | --- | --- |
| 基础边界 | core、infra、server 三个 lib，apps 拥有进程 | 核心语义、外部实现与产品服务具有不同依赖；无需再为每个模块创建 crate |
| SDK 模型 | 直接复用 Rig 消息、Conversation、响应、内容与结构化结果 | 删除逐字段同步的镜像，不重写 SDK 的折叠和回放规则 |
| 运行结构 | AgentRuntime 内的唯一控制器推进执行上下文，宿主拥有产品 Session 映射 | 受监督工作可以并发，停止入口独立于普通命令；详见 Agent 新方案 |
| 业务存储 | 每个会话一份 SQLite，全局库保存配置、路由和跨会话读索引 | 对话按 seq 追加并用 epoch 分组；会话内原子提交，全局索引可靠异步投影；详见会话日志新方案 |
| 工具继承 | 根域唯一对象池，父级 scope 快照派生 | 共享实例是构造性质，不能依赖同名查找或团队约定 |
| 资源生命周期 | 工具与资源分离，代次、租约与工作由监督者拥有 | 一个长期资源支持多个能力，取消等待不提前关闭资源 |
| 模型调用 | 固定请求计划、独立 attempt、经校验的客户端调用 | 重试与工具执行使用明确绑定，不从流片段推导操作资格 |
| 结果与动作 | SDK 输出/结果，加显式的宿主上下文动作 | 内容不会意外变成控制命令，失败也不被压成字符串 |
| 客户端一致性 | 事务 outbox、订阅屏障、查询版本和 dirty 水位 | 提交与通知之间可以恢复，旧查询不能吃掉新通知 |
| 恢复 | 恢复事实与意图，重建实例，未知外部操作不盲目重发 | 不伪造内存对象身份，不把不可判定问题藏进重试 |

不选择“给旧 trait 补 start/stop 并维持其余结构”：它无法表达多工具共享一份资源，也没有解决消息、持久化和取消的重复状态。也不选择复制一套完整 provider 无关 SDK 或完全采用通用 agent：前者重新承担协议维护，后者没有本项目的实例继承与监督约束。

## 3. 依赖与目录

```mermaid
flowchart TD
    UI[Sidecar Svelte / 手机 Web] -->|HTTP 查询与命令；WS 通知| SERVER[dolores-server lib]
    HOST[apps：Sidecar / 后续独立宿主] -->|启动、装配、退出| SERVER
    SERVER --> CORE[dolores-core：语义与状态机]
    SERVER --> INFRA[dolores-infra：外部实现]
    INFRA --> CORE
    CORE --> RIG[Rig canonical types / driver]
    INFRA --> EXT[SQLite / provider / MCP / 文件 / 终端]
```

目标目录按所有权组织，名称可以在实施中精简，依赖方向不能反转：

```text
crates/dolores-core/src/
  conversation/  # SDK Conversation 的业务归属、上下文动作与快照
  agent/         # RunMachine、StepDecision、输入等待与恢复决策
  model/         # 模型绑定、固定请求、调用校验与回放范围
  tools/         # 工具定义、语义契约、scope 与曝光
  runtime/       # 根域、资源、调用监督、调度与关闭
  commit/        # typed 业务变更、版本约束、提交 port

crates/dolores-infra/src/
  store/         # SQLite、迁移、codec、事务与存储查询
  models/        # Rig 驱动装配、有效事实、原生能力适配
  tools/         # 本地工具、MCP、终端、FFF、技能、环境实现
  artifacts/     # 持久媒体、输出与协议归档

crates/dolores-server/src/
  application/   # 产品用例、命令授权、会话监督与装配
  queries/       # 产品读模型与 DTO 投影
  contracts/     # 显式版本的 HTTP/WS 产品协议
  http/          # Axum 路由、提取器、错误映射与连接
  events/        # outbox 分发、订阅屏障与重同步

apps/sidecar/
  src-tauri/     # 窗口、托盘、气泡、系统交互和宿主生命周期
  src/api/       # 生成的 contracts、HTTP/WS transport
  src/state/     # 查询缓存、命令状态、连接状态
  src/features/  # 以查询数据渲染的产品功能
  src/platform/  # 桌面和浏览器的能力边界
```

core 不包含 SQL、Axum、Tauri、产品 DTO 或进程级业务 singleton。core 可以依赖 Tokio 的调度原语和 Rig 的 canonical 类型/driver，语义纯粹不等于把所有异步执行排除出去。具体 transport 的构造与配置属于 infra，不再为已有 `DynModel` 创造逐方法转发的第二个 Model trait。

infra 不依赖 server，也不直接广播产品事件。server 通过唯一提交路径取得变更和 outbox。桌面控制等依赖由宿主注入或通过明确 feature 启用，headless 服务不被迫初始化桌面。既有 FNM、PFS、FFF 等基础库继续作为实现依赖。

## 4. 事实、身份与唯一所有者

| 概念 | 含义与所有者 | 不能代替 |
| --- | --- | --- |
| DataSpace | 一份业务存储和服务权限范围 | 某个窗口或连接 |
| StoreEpoch / CommitSeq | 存储代次和该代次内的提交顺序 | WebSocket 包序号 |
| HostBootId | 一次服务进程实例 | 持久会话身份 |
| Session | 用户会话及其项目、工作区、当前上下文关系 | 一个活跃 actor 或工具根域 |
| ContextBranch / revision | 可追溯的上下文代次及其明确变更顺序 | run，也不是每条消息的时间戳 |
| Run | 一次已接受输入所触发的逻辑执行 | 一个模型请求或重试 |
| StepId | 一次固定模型决策输入及其计划 | wire response ID |
| InvocationId | 一份实际受监督工作的身份 | provider 的 call ID |
| CallOccurrence | `(model-attempt InvocationId, choice 中的调用位置)` | 全局唯一的 wire ID |
| RuntimeId / ScopeId | 根域实例与实际调用者的能力范围 | 会话或 HTTP principal |
| ToolId / ResourceId | 根域内的稳定工具身份、被管理资源槽位 | wire name 或某个连接代次 |

已有模型工作 invocation 就是 attempt 身份。`RequestPlan` 归属于 `StepId`，不再额外创建与之完全等价的 RequestId。SDK `CallId`、response ID 和 HTTP request ID 原样保留，用于各自的协议关联；显示字符串不能被重新解析为 typed ID。

需要防混用的业务身份使用私有构造的类型；日志展示不需要额外包装。持久记录与内存句柄分开，绝不把反序列化的字符串宣称为恢复了原来的 `Arc<Tool>`。

| 事实 | 唯一写入者 | 查询与派生 |
| --- | --- | --- |
| 可编辑会话与 run 控制 | SessionActor，经事务提交 | SDK Conversation、时间线、当前计划与待回答问题 |
| attempt 的观察结果 | 模型 worker 提交终态一次 | 消息来源、usage、诊断 |
| 工具真实执行结果 | 实际 worker，经事务提交 | 工具详情、审计、模型反馈 |
| 资源与工作实时状态 | RuntimeSupervisor | boot 范围的只读运行时快照 |
| 业务持久状态 | Store 的事务提交器 | 同一提交更新读索引与 outbox |
| 客户端缓存与草稿 | 对应客户端 | 仅展示/交互，不决定服务端运行状态 |

会话 actor 决定如何将已观察的结果送入模型上下文；worker 只拥有实际结果。后来查明的结果不能静默改写先前模型已经观察过的“结果未知”。

## 5. 会话、运行与上下文

### 5.1 Conversation 组合业务上下文

每个 ContextBranch 使用 SDK `Conversation`，保留消息顺序、身份、来源与变更。系统指令、规则、图像可见性和额外回放范围由业务上下文组合，不另维护可移动的 prompt。

请求输入从一个确定的会话版本投影。assistant 可以是实际尾项；provider 续传不补造 user 消息。图像占位、跨范围 native 降级只影响本次请求；真实压缩、编辑、回退或 reset 才产生持久变更。

ContextBranch 替代含义模糊的 epoch 整数：reset 保留旧历史，建立有父关系的新上下文，当前 run 可以显式继续到新 branch。普通追加只增加 revision。SDK 的进程内 lineage 不被当作持久 branch 身份，数据库在加载时恢复对应关系。

### 5.2 一个会话一个决策者

本节由 [Agent 执行内核方案](agent-runtime-redesign.md) 的职责边界补充并替代，最终结构为：

- 宿主：产品 Session、授权命令、配置装配和查询投影。
- `AgentRuntime` 内部控制器与纯 `AgentEngine`：执行上下文、Run、排队输入和决策的唯一推进者，通过 Journal 抽象记录事实。
- 同一运行时中的 supervisor：实际异步工作、结构化后代、停止准入与根资源关闭。

控制器通过工作观察推进，不持锁等待模型、工具或用户回答。停止操作直接作用于固定 RunId 的准入闩锁，不能被上下文重载或存储队列阻塞。后续 Run 不复用已取消令牌。

产品 SessionActor 如继续存在，只承担宿主命令与元数据职责，不能与 Agent 控制器共同写执行上下文。写入许可、唯一所有者与旧 worker 的独立结算能力继续成立，不能在关闭超时后启动第二个写入者。

外部输入有明确目标：新任务持久化为 queued run；运行中普通发送则作为固定 RunId 的 steer 立即接受，在一致性边界加入原 Run 的后续上下文，无需等待整个任务结束。旧模型请求保持冻结，接受修订后旧 Step 未准入工作被冻结；同一 InputId 的消息与应用回执关联，UI 不重复显示。显式排队、定向回答与运行中补充的完整规则见 [运行中输入](agent-runtime-redesign.md#33-输入目标新任务运行中补充与定向回答)。

### 5.3 状态分清结果与活动

```text
Run：Queued -> Active -> Draining(EndIntent) -> Finished(RunOutcome)
                         |
                         +-> 停止新准入，等待本地工作/子 Run/必要提交收尾

Run 内：Preparing / CallingModel / ExecutingTools / AwaitingInput / Recovering
```

先前“Stopped 后仍有本地活动工作”的普通终态语义已撤回。Draining 未结束前保留 Stopping/Finalizing，下一 Run 可以排队但不能开始。Finished 要求本 Run 的本地工作和必要记录已结束；无确认的远端效果单独报告 Unknown 并保留相应冲突限制，不被描述为已停止。详见 [停止契约](agent-runtime-redesign.md#7-run-状态与停止契约)。

模型切换在下一 step 的明确边界生效。对正在发送的请求不修改目标、凭据或参数。任意历史编辑与活跃 step 冲突时，返回明确冲突或先执行显式停止/编辑操作，不能让两个写入者同时改变上下文。

## 6. 工具、资源与父子继承

### 6.1 稳定工具对象

`Tool` 是根域内不可变的具体能力对象，包含描述、语义契约、实现选择和依赖资源。普通工具仍可以用一个 typed async 函数创建；复杂工具只需实现执行行为。

```rust,ignore
enum Implementation {
    Client { contract: ClientContract, executor: Arc<dyn ToolExecutor> },
    Provider(ProviderCapability),
}

trait ToolExecutor {
    async fn execute(&self, args: Value, call: &Invocation)
        -> Result<ToolSuccess, ToolFailure>;
}
```

本文 Rust 片段均是接口形状，不是已编译的最终签名。工具本身不实现无意义的 start/stop，不保存 agent 的当前 run、计划、问题或会话上下文。

普通函数的参数类型同时生成声明与本地解码边界，执行器拿到已经验证的 typed 参数。MCP 等动态工具从同一份不可变 schema 生成声明与校验器；无法支持的契约在装配时明确失败。参数验证发生在资源启动与工具 I/O 之前，避免声明一套、执行另一套。

ClientContract 表达函数或已验证的桌面控制/命令/编辑等语义，不固定 wire 版本。函数与 native 两种编码必须满足同一能力契约；给任意 shell 工具换一个 bash 名称不等于实现了原生 bash 的 restart 等语义。adapter 无法完整映射时明确不可用。

`available` 不再是工具定义里会过期的布尔值。可用性由依赖、权限、模型事实、资源及 adapter 编译结果派生为 typed 原因。搜索的 Local/Native/Auto 按能力角色选择实现，不硬编码某个工具名称。

### 6.2 继承由构造保证

```text
RootDomain.pool[ToolId] = 唯一 Arc<Tool>
child.view = snapshot(actual_parent.view)
resolve(parent, inherited_id) 与 resolve(child, inherited_id) 指针相同
```

父子 scope 默认共享不可变视图，限制和普通 hide 属于各分支局部修改。权限撤销有独立的实时权威状态，在等待启动、排队后及最终 I/O 准入点重新检查；不能拿 hide 代替 revoke。

可见性与授权分开：子级的授权上限不超过派生时实际父级可授予的范围，动态 load 也经过该限制。局部 hide 不撤销其他分支已经取得的可见性；真正的撤销覆盖所有受影响后代，不能通过重新加载或重新命名绕过。

创建子 agent 必须经过实际父 scope 的 fork 入口，同时取得派生预算。恢复 agent 使用相同入口及额外限制，不存在根据配置重建子工具集合的第二个 factory。子级只能使用根域，无根关闭权。

根域在根 session 的活跃实例期间跨多个 run 存在。关闭/重启后建立新的 RuntimeId；恢复的父子在新域中重新满足共享关系，不声称跨进程保留内存实例。配置或契约不兼容时在安全边界重建根域，不能以同一 ToolId 偷换对象。

### 6.3 资源独立且按代次拥有

一份 MCP 连接、终端会话或 FFF 索引可支持多个工具。ResourceSpec 描述构建，start 产生一代资源值，close 消费这一代；typed lease 绑定资源槽、代次和真实管理对象。

```text
Dormant -> Starting -> Ready -> Draining -> Closed
                 \-> StartFailed
```

监督者在启动前登记工作，合并并发 start，跟踪实际租约，并在关闭期间负责启动成功后的清理。成功产生的每个代次只有一个 close 所有者；启动失败前的部分分配由 driver 的启动清理契约负责，失败或 panic 不能伪装成已经完整关闭。

连接恢复与工具重建不同。只有 driver 明确支持重连，旧代次无活动租约，关闭结果可确认，且重新握手的契约匹配时才创建下一代。未知状态的 MCP/终端不能被静默 LRU 驱逐。容量不足明确返回原因；可安全重建的无状态资源可以按既定策略回收。

资源句柄和内部任务不能逃离监督范围；驱动新增 task 必须登记。租约有效期间访问底层值，不把脱离租约的裸 client 交给调用方。第三方驱动必须通过同一生命周期验收，不能仅靠 trait 签名宣称任意实现都安全。

## 7. 模型交互：快照、计划、尝试与决策

### 7.1 事实与策略

模型绑定包含 SDK driver、明确的 provider/model 目标、有效模型事实、回放范围和原生能力编译支持。SDK 已表达的事实直接使用 ModelSpec/ModelFacts，用户覆盖进入同一有效来源，保证 planner 与 encoder 一致。

用户偏好、运行预算和模型事实分别建模。生成选项优先使用 GenerationOptions，provider 扩展使用 ProviderOptions；未设置的 temperature 等参数保持未设置，不能用统一的默认值、范围或模型命名猜测覆盖新模型的用法。

SDK 无法表达但真实需要的事实才增加小范围扩展。未知能力不是已支持；只在具有证据的范围自动选择 native。第三方兼容 API 不自动获得官方服务的托管能力。

### 7.2 RequestPlan 是完整不可变计划

编译输入是会话快照、模型绑定、有效策略和 scope 视图。产出私有持有的 SDK CompletionRequest、实际客户端绑定、provider 绑定及不可用原因，归属一个 StepId。

消息、目标、选项和声明一起冻结；声明与执行来自同一批 Arc 工具。raw 参数不能再覆盖模型身份、历史、工具、工具选择或其他已拥有的结构化语义。alias 只有在本次声明中实际发布才是可调用名字。

同一步的重试使用原计划；配置变化需要重新规划成新的 step，不能在重试中悄悄换模型或能力。provider 执行能力在每次网络准入前重新检查权限。

### 7.3 一次尝试只由 SDK 折叠一次

每次网络尝试是受监督的 model invocation。保存 SDK 完整响应；错误或取消时在释放 stream 前取得 `partial()`。SDK 决定哪些项已经定稿和可保留，Dolores 不从文本拼回消息，不给空响应补造 assistant。

完整/部分响应、typed provider 错误、传输 request ID 和 usage 保存在不可变 attempt 记录中。UI 预览是按 `(attempt, Part)` 的投影，不能作为模型历史。未定稿片段与 SDK 因完整性规则剥离的 native 项不能被业务代码重新装回去。

重试资格取决于是否存在可确认的未执行结果、幂等凭据或其他协议证据，不能只看 retryable 标签。每次真实网络尝试都必须进入监督和预算；SDK/HTTP 层隐藏的自动重试需要关闭或显式接入，尤其不能绕过 provider 托管能力的副作用判断。

### 7.4 响应事实导出下一步

`StepDecision` 表达 Finish、ClientBatch、ContinueProvider、AwaitInput、BudgetStop 或 Fail。它从响应、策略和已验证的 provider 控制语义导出，不成为第二份可随意修改的响应状态。

provider 特有控制信号由对应 adapter 解释，优先读取 typed extras；缺失字段时只在该入口读取 raw 并用真实编解码夹具约束。未知停止原因拒绝，不能由通用循环匹配 JSON 字符串。续传预算与普通 step 预算一致。

已验证的 provider 续传若需要不同的会话停止语义，由 adapter 产生有来源、可核查的历史投影，并保存该决策；原始响应保持不变。不把所有未知 finish reason 统一改成成功。

### 7.5 执行资格不是 ToolCall 的固有属性

完整响应允许进入客户端阶段后，逐个调用产生 `BoundCall` 或明确拒绝结果：

- 不属于 unfinished_calls，且 invalid_arguments 为空。
- 名称确实属于原计划的客户端绑定，参数符合构造边界。
- 保留原始 typed CallId、CallOccurrence、ToolId 和同一 Arc 工具。
- 真正的资源与 I/O 准入仍检查当前权限、取消和预算。

完整响应中的 malformed/未知工具得到对应错误反馈，其他合法调用按批次策略执行。失败或未完整结束的响应不直接执行其中的调用。真正由宿主截断并继续的回合使用 SDK 的 continued 语义，而不是手动清除停止状态。

provider 托管能力保留为 provider 观察记录，不制造本地执行器、伪 invocation 或客户端结果。未来新 provider item 可以保留在 opaque 归档中，展示不理解它也不能导致本地执行。

## 8. 执行、结果、取消与上下文动作

### 8.1 一个结构化结果

工具输出直接使用 `rig::tool::ToolOutput`，保存 Text/Json/多模态内容的真实类型。对于已知执行结果，`rig::tool::ToolResult` 拥有成功、失败、拒绝或跳过的互斥分类，删除独立 `ok` 字段和 Dolores 的镜像内容枚举。它与 completion 消息中的工具结果载体用途不同，不能因名称相同而混用。

普通函数工具可以返回 `Result<ToolSuccess, ToolExecutionError>`，构造器自动提升到执行接口；ToolSuccess 组合输出和可选的上下文动作。执行接口只额外区分 SDK 不能表达的一项语义：`ToolFailure::Reported(ToolExecutionError)` 与 `ToolFailure::ExternalOutcomeUnknown(evidence)`。远端 adapter 必须在有副作用的传输边界给出这种判断，不让 runtime 根据错误字符串猜测，也不把网络错误默认当作已知未执行。

已知失败不表示外部世界完全没有改变：发生过的部分结果同样需要报告。未知结果则表示缺少足够证据确认操作结局。工具错误保留分类、代码、retryable 及诊断来源，模型反馈和界面文本在最后投影；未知结果的模型反馈由明确规则生成，不冒充 SDK 已经拥有该业务状态。

长期操作可以持续发布受监督进度；明确的后台进程由资源或子工作拥有，不通过裸 tokio::spawn 脱离根域。函数返回一次不意味着其全部资源已关闭。

### 8.2 三条状态轴

| 状态轴 | 说明 |
| --- | --- |
| worker 生命周期 | Planned、Admitted、Dispatching、Running、CommitPending、Settled |
| 实际执行认识 | Known(structured result) 或 ExternalOutcomeUnknown(evidence) |
| 等待者状态 | Observed(result) 或 Detached(invocation id, reason) |

这三者没有第二套业务所有权：它们分别回答工作是否还在、实际结果是否可知、某个等待者是否继续等待。停止等待不提交假的 worker 失败，worker 仍执行也不能被宣称已经成功关闭。

有副作用的 I/O 前先提交执行意图；结果提交成功后才能释放结算责任。数据库失败使工作进入 CommitPending 并停止后续有副作用的推进；未保存的结果不能通过队列已接收或最终 flush 被当作持久成功。

后来取得可验证的外部结果时，追加带来源的核实记录，当前详情据此派生；不修改最初的未知记录，也不重写模型此前的观察。是否向仍活跃的模型提供更正，由其 SessionActor 在明确边界决定。无法核实的操作继续保持未知，不能因时间经过而自动变成失败或成功。

### 8.3 上下文动作是提议，有独立应用回执

上下文动作只表达当前需要的 AppendUserContent、Reset 等类型，不从 JSON 结果猜测控制命令。它绑定原 Run、Step 和 ContextBranch。

runner 在批次边界按原调用顺序决定动作，验证原 step 仍是可推进的 step，并以当时确定的会话 revision CAS 提交动作与回执。原始模型请求的 revision 不等于应用时 revision：模型回复和工具结果会合法地增加会话版本，不能让正常批次全部因旧版本被拒绝。

Reset 是控制屏障：其左侧已开始工作先结算；右侧尚未执行的旧上下文调用产生明确的 skipped 结果，不能继续做外部写操作。旧分支保留完整调用/结果审计，然后一次事务切换到新分支及 summary。同一步不允许含义冲突的多个 reset 采用“最后一个覆盖”。

会改变上下文代次的工具必须在契约中声明该能力并采用屏障调度。普通函数或 MCP 的数据结果不能临时升级为 reset 权限；返回未获授权的宿主动作属于契约错误。

等待者已经退出、旧 run/step 已结束或 branch 被替换时，结果保留，动作不应用，并保存拒绝原因。动作操作 ID 与应用回执同事务保存，使重复投递可识别。上下文动作是否应用不决定已经发生的外部副作用是否重试。

### 8.4 预算与调度

I/O、后代容量、深度、时间和模型调用预算由根树统一拥有。等待子 agent 或用户输入不占用它们运行所需的 I/O 额度。排队和取消有界，关闭使用同一截止时间。

资源启动也是受监督工作；等待资源 Ready 的调用不能占着启动所需的最后一份额度或锁。资源依赖必须显式且无环，启动与调用按同一固定顺序申请多项资源，不能把循环依赖藏进 driver。

读写冲突从保守的根域读/独占写规则起步；只有工具能声明可靠的冲突键时才细化。MCP advisory annotation 不单独授权并行写或自动重试。预算常数是策略配置，不成为工具类型语义。

attempt 的 usage 只归一化、结算一次；并发请求先预留可执行预算，再根据规范化结果结算。provider 无法强制的成本不能被展示成已经严格保证的硬上限。

缺失 usage 表示未知，不能按零费用释放全部预留。后续可核实的 usage 作为同一 attempt 的新证据更新账目，不重复计费，也不覆盖先前的已知来源；无法核实时按明确的保守预算策略处理。

## 9. 历史单库存储与提交协议（存储布局已替代）

本节保留原设计的推导与记录。DataSpace 单库、分支存储及跨项目/会话共同原子提交不再是当前目标，布局和新实施顺序以 [会话日志方案](conversation-storage-redesign.md) 为准；其中可独立成立的提交、幂等和通知机制由新方案按单会话边界重新采用。

### 9.1 每个 DataSpace 一个业务数据库

将项目/会话元数据和各 session 的 conversation 数据收敛到一份 SQLite 数据库，session 目录只保留工件及私有工作文件。大响应、媒体和输出进入工件存储，不把所有数据塞入一张 JSON 表。

该选择是原子性目标的推导：项目列表、run、会话消息、结果、动作回执和 outbox 需要共同提交。SQLite WAL 的多 ATTACH 数据库事务不提供整体跨库原子性，保留现状需要额外分布式提交/补偿模型，复杂度没有当前收益。[SQLite WAL 约束](https://www.sqlite.org/wal.html)

一个受监督提交器串行处理短写事务；查询使用独立只读快照。不在事务中等待网络、工具或客户端；配置 busy 处理、checkpoint 和持久化策略，并验证受支持系统上的崩溃行为。SQLite 同时只允许一个写事务，序列化写入不会丢失它本来不存在的并行写能力。[事务文档](https://www.sqlite.org/lang_transaction.html)

### 9.2 核心存储关系

| 记录 | 关键约束 |
| --- | --- |
| store_meta | StoreEpoch、当前 CommitSeq、schema/codec 版本 |
| projects / sessions | 真实关联、版本与 tombstone；列表查询不重新扫描目录猜测 |
| inputs / runs | 输入来源、队列、父 run、当前状态与实际拥有者 boot |
| context_branches / conversation_changes | branch 父关系，SDK 消息/变更的版本化保存，revision 唯一 |
| steps / attempts | step 计划及来源；attempt 使用 model InvocationId，终态只能提交一次 |
| invocations | 实际工作身份、原工具快照、调用 occurrence、执行阶段及结构化结果 |
| observations | 模型实际观察的结果版本，区别于 worker 后来查明的结果 |
| context_operations | 原调用、动作类型及 Applied/Rejected 回执，操作 ID 唯一 |
| plans / input_requests | 必须属于生产它们的 run，回答/结束使用版本 CAS |
| command_receipts | principal/CommandId 唯一，规范化请求指纹与可重查的回执 |
| outbox | 同事务产生的提交序号与 typed invalidation key |
| artifacts | 工件身份、内容校验、持久引用与回收状态 |

具体 SQL 可以合并不必要的表，但上述约束必须保留；不能用可任意修改的 ext_data 取代它们。用户历史、生成尝试和运行审计具有不同事实身份，必要的物化副本要标明来源，而不是持续同步两份可变权威。

### 9.3 唯一提交入口

```text
验证业务变更与预期版本
  -> BEGIN
  -> 写入事实及必要的同步读索引
  -> 增加 CommitSeq
  -> 写命令/动作回执及 outbox
  -> COMMIT
  -> 返回 CommitReceipt
  -> 唤醒 outbox 分发
```

核心调用提交 port，infra 实现事务。数据库成功回执是持久化完成点，入队不是。SDK outbox 作为待保存会话变更接入此入口，不能另有一个独立 writer 写同一份历史。

SessionActor 的提交能力固定到其 session；worker 的结果提交能力固定到原 Invocation，不能顺带编辑任意会话。服务配置等其他聚合由对应产品命令拥有。接受排队输入也经该 session actor 的命令通道决定，后台完成事件与外部命令不会成为两个 run 控制写入者。

actor 的工作副本只有提交后才成为公开的已保存状态。失败时回到最后提交版本或明确停止并重新加载；不忽略恢复错误、不用空历史掩盖损坏。查询不通过 flush 或隐式修补才能变得正确，也不在读取中删除历史。

### 9.4 命令重试与结果查询

每个会改变业务状态的外部命令带 CommandId。相同 principal、DataSpace 和 CommandId 的相同规范化参数返回原回执，参数不同返回冲突。创建输入、queued run、回执和 outbox 必须同事务完成。

HTTP 超时后客户端可重查或用同一 ID 重试；接受后的命令不归属于那次请求连接。回执返回命令/实体身份及提交水位，客户端随后查询，不把命令返回值拼成另一份业务快照。

### 9.5 工件与数据库的边界

工件先通过 BlobStore 持久写入、校验并取得引用，再由数据库事务引用它。文件成功而数据库失败产生可回收孤儿，不能先提交一个指向未完成写入的引用。

暂存引用和读者持有期阻止 GC 删除尚待提交或仍在使用的工件；崩溃后的孤儿在保留期及引用核对后回收。数据库与任意工作区文件操作不被宣称是一份事务；多文件部分成功必须如实报告。

SDK 归档使用明确版本的 codec 和校验工件。已知媒体槽位可以外置并原样还原，未知 raw/opaque 数据可以整体归档，不能靠猜测字符串内容改写它。备份和恢复通过受控存储操作进行，恢复/克隆时轮换需要轮换的 StoreEpoch，不直接复制运行中的单个 db 文件。

## 10. 流式内容：查询可见之前先持久化

流事件由 SDK 折叠，UI 预览使用另外的展示投影。两者职责不同：预览投影不生成新的 CompletionResponse。

SDK 事件按大小/时间窗口分批提交到 attempt 的 preview journal 和读索引，提交后广播 preview invalidation。缓冲有界，存储变慢形成背压；用户已通过查询看到的片段不能只存在于进程内存。

原始可接受事件与 preview 水位使用版本化记录。未提交的内存片段不对客户端宣称持久；崩溃恢复显示最后提交的中断预览，不补造成功消息。

worker 的观察终态在一个事务中保存 attempt、usage 和终态展示投影，并退休活动预览；随后 SessionActor 根据当前 run/step 决定是否将该观察追加为 SDK 会话消息，提交观察回执。worker 不取得会话编辑权，旧 actor 退出也不阻止真实结果被保存。

终态卡片与其后来建立的会话消息共用 attempt 来源身份，产品查询只投影一条；尚未成为模型历史的结果保留明确归属。这样查询始终能看到活动预览或已保存终态，不依赖消息恰好同步提交，也不重复显示两遍。模型只有在 actor 提交该观察后才能进入依赖它的下一 step。

原始流事件保留策略与完整响应归档分别定义；压缩/清理不能丢掉恢复所需事实或模型观察记录。大输出分页读取，时间线只加载窗口，内存不随历史总量无限增长。

## 11. 通知、订阅屏障与多端查询

### 11.1 轻量通知的可靠来源

事务 outbox 是 durable invalidation 来源，后台分发允许重复，不要求每条只发送一次。进程在 commit 后、broadcast 前退出，记录仍在，下次连接可重放或完整重同步。

通知只包含 StoreEpoch、HostBootId、水位和 typed entity key，不带消息、参数、错误正文或状态内容。广播面向该 DataSpace 中所有有权限的 client，权限过滤不改变任务所有权。

CommitSeq 表示提交顺序，不是每个客户端应收到的连续包序号；过滤、合并和重复都合法。通知合并保留 dirty key 的并集，不能仅保留最后一个 key。

### 11.2 新连接协议

```text
连接并完成认证
  -> 服务端注册广播接收器
  -> ready(StoreEpoch, HostBootId, committed watermark)
  -> 客户端才启动首次查询
  -> ready 后的通知继续排队/消费
```

ready 是订阅屏障，不表示客户端已有数据。首次查询返回同一存储范围内、至少覆盖要求水位的快照；如果所需版本不可提供，明确要求重同步，不能无限等待。

重连携带已观察游标；保留期内补发 invalidation，游标失效则 resync。HostBootId 改变使所有实时状态失效，StoreEpoch 改变使对应业务缓存失效。心跳携带当前轻量水位，可检测桥接或分发遗漏并触发补查。

慢 client 有独立的有界缓冲和发送截止时间，lag 后发送 resync 或断开重连；它不能堵住生产者、其他 client 或服务退出。没有周期轮询业务数据作为正确性依赖。

### 11.3 查询缓存必须保存 dirty 水位

每个 query key 保存 scope、连接/页面 generation、cached version、wanted version 和最多一个在途查询。新通知提高 wanted 水位；查询返回不能清掉等待期间出现的更新。

```text
响应范围/页面 generation 不匹配 -> 丢弃
响应版本低于已缓存版本          -> 丢弃
响应版本尚未覆盖 wanted         -> 可展示为旧数据，继续补查
响应覆盖 wanted                 -> 标为最新
```

响应数据和 CommitSeq 在同一个数据库读快照中取得。不能读完数据后再附上更高水位。列表创建/移动/删除同时更新项目、会话集合等相关失效键，避免只有 sessions 总表能刷新。

运行时快照另带 HostBootId 和 LiveRevision，不伪装成与数据库同一个原子时刻。需要跨这两类事实的界面明确展示持久结果及活动覆盖，读取 boot 变化时重查。分页采用 branch、稳定锚点和版本约束；发生编辑或范围切换时清理旧页面，迟到响应不能混入新时间线。

## 12. Server、宿主与前端

### 12.1 服务接口

server 的 Application 是装配与产品入口，下面分离 Commands、Queries 和 Subscription。CoreService 等重叠 façade 不再层层转发同一职责。

Axum 使用 typed 路由与提取器，统一映射 NotFound、Conflict、Unavailable、InvalidInput、Unauthenticated 等业务错误。移除所有操作都经过 string/Value dispatch 并统一返回 400 的最终形态。

接口以 `/api/v1` 显式版本化，例如：

| 操作 | 接口形状 |
| --- | --- |
| 提交/查询运行 | `POST /sessions/{id}/runs`、`GET /runs/{id}` |
| 停止运行 | `POST /runs/{id}/cancel` |
| 会话与时间线 | `GET /sessions`、`GET /sessions/{id}/timeline` |
| 工具详情 | `GET /invocations/{id}` |
| 模型、资源及环境 | 对应 typed 配置命令与查询 |
| 轻量通知 | `/events` WebSocket |

Rust contracts 是产品协议来源，`xtask contracts` 生成 JSON Schema 和 TypeScript；CI 检查生成结果、实际序列化和前端使用一致。SDK serde 类型、SQL 行或 raw provider 数据不直接成为公开 DTO。

### 12.2 手机访问的信任边界

默认本机访问；开放其他设备时先建立明确的设备身份与读/控制权限。HTTP 命令认证，WS 在发送 ready 和注册可见范围前认证，撤销设备时立即停止其访问。广播仅覆盖授权 client。

浏览器 WS 可以先发送受限的认证帧，服务端设置认证等待时间与大小上限；不在普通日志或 URL 中放长期凭据。远程接入使用受保护通道及明确的 Origin 策略，CORS 不充当身份认证。

设备权限与工具 scope 的权限是两种授权：断开或撤销设备不会自动结束已接受的服务端任务，工具权限撤销则影响后续 I/O 准入。原生窗口和系统操作留在宿主能力接口，手机不会误操作自己的文件路径来代表 PC 工作区。

### 12.3 Sidecar 状态结构

前端按 server 查询渲染，只有连接状态、命令 pending、草稿和交互状态归客户端拥有。统一 query cache 替代各功能自行订阅、猜测 agent 状态和维护重复错误快照的逻辑。

features 中使用小型 query/action/controller 模块组合，组件负责渲染，不把工具详情、生命周期和 HTTP 分发塞进一个文件。Markdown、工具结果、reasoning、引用和 provider 观察按明确 card 类型渲染，未知内容有安全降级。

窗口、托盘、气泡、剪贴板和标题栏服务地址使用 platform 接口。窗口宽度恢复、透明表面、气泡命中区等既有系统问题保留真实宿主回归；不能只用浏览器测试推断它们正确。

## 13. MCP、本地工具与长期任务

MCP stdio、Streamable HTTP、旧 HTTP+SSE 都是资源 driver 的 transport 选择，业务工具使用同一契约与结果。协议协商在工具执行前完成，不能在一次调用可能已经执行后换 transport 再发一次。

旧 SSE 的事件读取、POST 调用、待响应表与关闭都归资源监督；重连不会自动重发未确定结果的请求。MCP 错误保留结构化分类，目录探测使用独立服务 scope，不能把探测 client 当作父子共享的执行实例。

动态 load 先解析和验证整批元数据，再从根池取得规范工具并原子曝光；unload 只改变本 scope 的曝光，资源关闭遵守独立生命周期。重连后声明不兼容时明确拒绝，不能保持相同身份却让参数含义改变。

本地文件、终端、FFF、技能、环境安装等实现迁入 infra。PFS/大输出、进程进度和查询句柄有明确所有者及保留策略。环境安装等没有用户 agent 的服务工作也从 DataSpaceSupervisor 派生 service scope，不依赖全局临时 manager。

问题等待、计划与图像操作使用实际 Invocation 的会话服务。回答请求使用 run/request 归属及版本 CAS，过期问题不能唤醒下一次 run。所有等待让出 I/O 预算，取消后具有明确的结束记录。

## 14. 崩溃恢复、删除与关闭

### 14.1 恢复按可知事实分类

| 启动时发现的记录 | 行为 |
| --- | --- |
| 已持久接受且未开始的 queued 输入 | 恢复排队，保持同一 CommandId/RunId |
| 已完整保存的 attempt 或工具结果 | 复用事实，按会话观察/动作回执决定是否还需应用 |
| 已记录派发意图但没有可确认结果的外部操作 | 标记外部结果未知，按 adapter 证据协调；不默认重发 |
| 旧 boot 的活跃 run / 等待输入 | 标记中断/可恢复状态，重新验证后显式继续 |
| 缺失或无法解码的历史/工件 | 明确隔离并报告，不当作空历史 |
| 旧 live scope、连接、锁或 Arc 身份 | 不恢复，创建新 RuntimeId 和资源代次 |

同一 DataSpace 同时只有一个执行宿主，取得进程级独占所有权后才能启动 actors。若要支持未来分布式多宿主，需要另立租约/fencing 设计，不能把本地锁当成分布式协议。

上下文恢复使用相同父 scope 派生规则，恢复子 agent 可以有独立会话和 run，但其结果应用到父上下文必须通过原 run/step 的明确动作。容量不足明确失败，不绕开预算另造根域。

### 14.2 删除是业务状态变化

运行中的会话先 tombstone、停止推进并通知查询；保留其活跃工作及审计归属。待实际工作、读者及工件引用释放后再回收数据。不删除用户拥有的工作区文件来完成会话清理，也不先删除数据库让迟到结果无处保存。

### 14.3 关闭只有一个监督链和截止时间

```text
停止接受新工作
  -> 取消推进，关闭各根准入，传播到所属子工作
  -> 等实际 worker、结果提交、资源关闭和 actor 退出
  -> 确认 Store 已提交的终态
  -> 停止连接/分发，关闭存储，释放宿主所有权
```

全链共用一个 deadline。超时返回列明未完成工作的 ShutdownReport，保留监督责任；宿主若继续运行就继续监督，若最终被结束则下次按崩溃恢复规则处理。不能用丢弃 task、清空索引或成功返回掩盖未完成。

完整关闭表示本服务拥有的工作和资源已清理、应保存的结果已提交；它不把已经记录的远端未知结果改写为“远端操作已取消”。关闭和外部执行结局仍是不同事实。

慢客户端不延长该截止时间。气泡/托盘隐藏不进入关闭链；退出宿主才进入。数据目录切换是旧 DataSpace 的关闭与新 DataSpace 的启动，不允许未经清理直接替换全局指针。

## 15. 必须成立的不变量

| 编号 | 不变量 |
| --- | --- |
| I01 | 一个 scope 的会话变更只有其 SessionActor 决定，公开持久状态必须已经提交 |
| I02 | 同一 CommandId 的同参重试只产生一份业务接受记录，异参明确冲突 |
| I03 | 事实、必要读索引、回执、CommitSeq 和 outbox 原子提交 |
| I04 | 同一 RuntimeId/ToolId 只有一个对象，实际父子继承可用指针相等验证 |
| I05 | 工具不捕获调用者状态，计划/问题/图像/结果均归实际 Invocation |
| I06 | 模型请求、声明和 dispatch 来自一个不可变计划，不能迟查可变目录换对象 |
| I07 | malformed、unfinished、未曝光或 provider 托管调用不进入本地执行器 |
| I08 | typed CallId 保留，重复 wire ID 的不同出现有不同本地关联 |
| I09 | 启动、排队后及 I/O 最终准入与撤销/关闭有明确线性化顺序 |
| I10 | 取消等待不释放仍在执行工作的租约与结算责任 |
| I11 | 每个成功资源代次只有一个 close 所有者，完整关闭不能越过活跃工作 |
| I12 | SDK 是模型响应折叠及协议回放规则的唯一实现，业务只补自身隔离条件 |
| I13 | 工具 JSON/多模态/拒绝/错误在最终投影前不被统一压成字符串 |
| I14 | 旧 run/step 的上下文动作不能应用到新上下文，动作及回执原子保存 |
| I15 | 模型已观察事实与后来查明的执行事实都保留，不互相改写 |
| I16 | 用户可查询的流片段已经持久，预览退休与终态出现没有空窗 |
| I17 | 每次查询的数据与其水位来自同一快照，旧响应不能清除新 dirty 水位 |
| I18 | 每次连接在查询前完成订阅屏障，lag/重连/重启有明确重同步规则 |
| I19 | provider 副作用未知时不盲目重发，usage 和终态不重复结算 |
| I20 | 外部连接与 UI 生命周期不拥有任务，关闭使用同一监督链和 deadline |

这些是目标模型的验收约束，不是宣布当前 Rust 已经满足它们。检查不仅覆盖每个不变量，还要覆盖它们组合时的交错，例如 reset 与迟到结果、撤销与重试、提交失败与 shutdown。

## 16. 验证与目前证据

### 16.1 已有证据的准确位置

- [Rig 语义探针](experiments/rig-045-semantics/README.md)：八项实际 SDK 行为核实，不是业务修复验收。
- [工具生命周期实验](experiments/tool-runtime/README.md)：先前四原语模型的有限状态探索及负对照，不证明本文新增的提交和协议约束。
- [本轮一致性推演](experiments/architecture-consistency/README.md)：三个正向配置遍历 188 个状态、365 条迁移，五个负对照均找到反例，九项实验测试通过。
- 本轮另外构造了本地观察相同、远端执行次数不同的两个崩溃世界，说明必须保存 ExternalOutcomeUnknown。

新增实验只覆盖一个代表客户端、两次提交及有界崩溃/查询，不是对完整多端网络、SQLite 或实际 Rust 的形式化证明。公平调度和网络最终可用是收敛讨论的前提，不能把有限终态检查称为无限 liveness 证明。

### 16.2 生产验收矩阵

| 范围 | 必须真实覆盖的行为 |
| --- | --- |
| 存储 | 各事务边界崩溃、磁盘失败、同命令并发重试、outbox 补发、codec 升级、工件孤儿回收 |
| 模型协议 | OpenAI Responses/Chat、Anthropic；完整与中断流、reasoning/native/opaque、调用双层身份、过滤/长度/未知停止、原生搜索及续传 |
| 工具 | 错误 JSON 的写入/MCP 执行计数为零；重复 ID 关联正确；结构化结果；reset 左右屏障；后台工作持续监督 |
| 资源/子级 | 并发单次启动、失败与 panic、重连代次、实际父子对象、scope 独立曝光、迟到撤销、跨 run 租约、关闭截止时间 |
| 恢复 | dispatch 前/后崩溃、结果已存但未观察、动作已应用但回执响应丢失、旧 boot 输入等待、未知外部操作协调 |
| 多端 | 至少两个真实 client；订阅前后每个交错点、查询期间通知、乱序 HTTP、lag、重连、游标过期、boot/store 变化、设备权限 |
| UI | 初建会话同时出现在项目与 sessions；流式无空窗；工具详情/复制/Step hover；窄屏与长时间线；页面切换迟到响应 |
| 宿主 | Linux/Windows/macOS 的构建和原生窗口/气泡/托盘恢复、宽度稳定、隐藏与 Quit、端口及服务地址展示 |

真实 provider fixture 验证编解码，不以 mock 结构体代替。付费 live smoke 验证单列记录；未执行则明确标注。静态契约检查保证 core 无 SQL/HTTP/窗口依赖，业务实现无未登记的异步工作，生成 TS 与 Rust DTO 一致。

### 16.3 成本与性能约束

根树有 T 个工具、R 个资源槽、A 个 agent、H 个上下文消息：规范对象是 O(T + R)，普通 fork 只共享视图，不能复制成 O(A × T) 个工具对象。使用 Arc<BTreeMap> 时 fork 为 O(1)，首次分支写入为 O(T)，不能把 COW 的写成本也宣称为 O(1)。

请求声明编译至少读取实际曝光工具，序列化至少读取实际发送历史；不声称无条件 O(1)。消息/响应以 Arc 或工件引用共享，避免不必要的内容深拷贝。查询分页、缓存数量、流批次、任务队列和订阅缓冲均有明确上限及背压。

基准覆盖长历史、多个 client、多个子 agent、大输出与慢磁盘，记录延迟、内存、DB/WAL 增长和关闭时间。在测量前不编造性能提升比例。持久审计按明确保留策略压缩，不能靠任意删除结果使内存/存储图表好看。

## 17. 实施顺序与一次性生产切换

阶段只安排工程依赖，不降低最终语义，也不允许长期双写：

| 阶段 | 交付物 | 进入下一阶段的条件 |
| --- | --- | --- |
| P0 目标与反例 | 本文、类型边界、负对照和验收清单 | 核心决策明确，未决业务语义已经消除；本阶段已完成设计推演 |
| P1 存储内核 | 单库 schema、typed commit、回执/outbox、工件与版本化 codec | 崩溃/重试/失败注入验证，不依赖旧 writer 才能正确 |
| P2 核心状态机 | Conversation、SessionActor/RunMachine、身份、快照与恢复规则 | 一个会话一个决策者，输入/编辑/run 边界验证 |
| P3 模型与工具 | 固定计划、attempt/partial、BoundCall、结构化结果、上下文动作 | 真实 SDK 夹具、坏参数零执行、父子实例及资源监督回归 |
| P4 基础设施接入 | provider、本地工具、MCP 三种 transport、终端/FFF/环境 | 外部实现只经过新提交和监督入口，旧 handler/状态副本删除 |
| P5 服务与客户端 | typed HTTP、outbox/WS、统一查询缓存、Svelte 功能投影 | 两端交错测试、无空窗与各原生宿主行为验证 |
| P6 导入与切换 | 旧数据只读导入、核对报告、目标目录切换、旧路径清理 | 全部不变量与产品验收完成，删除临时开关/兼容执行路径 |

P1–P5 可以使用临时数据库和协议夹具验证。生产切换前，旧版本仍是独立的可恢复来源；新旧运行时不能同时写同一份真实用户数据。最终一次切换使用目标入口，删除双轨 façade、兼容 runner、旧通知桥和绕过提交的写入。

导入保留历史内容、顺序、父子及项目关系。不能推断的旧 run 归属明确记作导入来源，不伪造一个正常 run；该历史缺失不进入新生产类型的默认值。导入校验计数、内容校验及引用，失败不切换，原始数据不覆盖。

本次不对所有旧接口永久兼容。需要维护的是用户数据的可解释性和业务目标，而非旧类型布局。旧数据库升级转换只存在于存储边界，生命周期/执行核心中不保留旧思路的分支。

## 18. 删除清单与完成定义

最终必须删除或完全替代：

- prompt/history 双状态、空 user/assistant 兜底、手工文本重建模型响应。
- SDK 输出/错误镜像、`ok + output`、靠字符串恢复错误分类的中间模型。
- 工具上固定的 provider wire 版本，以及通用 runner 内的 provider JSON 判断。
- 子 agent 重新装配工具、工具捕获父会话状态、重复的 registry/manager 身份。
- 会话多库中的跨库逻辑提交、enqueue 冒充 commit、最后 flush 才知道失败的成功路径。
- 任意 ext_data 所拥有的协议/生命周期权威状态、读取时删除尾部历史的修补。
- 提交前通知、无 outbox 的唯一广播、前端以事件正文维护另一份业务状态。
- 各组件独立的刷新竞态处理、旧响应清 dirty、业务轮询作为主要正确性机制。
- generic string/Value 的最终业务路由、手工双份 Rust/TS contracts、core 的进程业务 singleton。
- 用 Drop/abort/清空 map 宣称完成关闭的路径、未知副作用自动重试。

完成需要同时具备：

1. 新目标模型在真实调用链中生效，旧执行/写入路径已经删除。
2. I01–I20 各有对应构造约束、关键代码入口和生产验证证据。
3. Linux/Windows/macOS 验证记录及未执行的检查清楚可见，已承诺的跨端行为通过实际测试。
4. 旧用户数据导入可核对、可回退，存储/API 格式有明确版本。
5. 没有仅靠隐藏错误、补默认值、增加兼容分支或丢弃工作维持的成功状态。
6. 用新的 provider、持久工具、父子并发和断线 client 重新审视后，不需要破坏已有所有权或引入第二份权威状态。

若某个完成条件发现模型冲突，先修订模型和反例，再调整实现。最终以满足目标的最小自洽系统为交付，而不是以重构文件数量或测试数量为交付。
