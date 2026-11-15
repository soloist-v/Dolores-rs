# 统一工具抽象、运行时生命周期与实例继承设计

后续整体重构以 [Dolores 目标架构](dolores-target-architecture.md) 为主方案。本文保留四原语推演、首版实现与验证记录；不能用已经落地的类型限制新的目标模型。

2026-10-28：Agent 边界、停止收尾与父子实例继承以 [Agent 执行内核重构方案](agent-runtime-redesign.md) 为最新契约，生产执行链已切换，验证范围见其第 18 节。共享对象池和资源租约原则保留；取消等待后仍受监督的工作保持 Draining/Stopping，直到实际结算。

状态：V2 首版已落地，生产调用链已切换到统一运行时；验证范围与首版策略见第 15 节。Rig 0.45 的语义复审发现模型交互类型仍需调整，修订边界与待实施内容见第 16 节，不以首版通过编译和回归代表这些语义已经完整实现。

日期：2026-10-21。

整体重构已将本文首版实现从 `dolores-core` 物理迁到 `dolores-infra`，以下源码链接已更新。本文的首版生产切换记录不表示新单库/SessionActor 已接管产品；后续进度见 [目标架构实施记录](dolores-target-implementation.md)。

范围：`dolores-core` 的工具与 agent 运行时，以及 `dolores-server`、Sidecar 必需的协议和展示适配。

本文定义目标约束，提出满足约束的候选模型与实施路径。目标约束、候选抽象、运行策略和迁移措施分别评审，不能因为某个类型已经写进文档，就把它视为不可调整的前提。Rust 片段用于描述接口形状，省略辅助类型、错误转换和具体泛型约束，实际名称、可见性和签名以第 15 节链接的源码为准。

2026-10-30 后续设计：[Agent 通信、调度与生命周期重构方案](agent-communication-and-lifecycle-redesign.md) 定义统一 `agent` 工具、TaskScope、协作消息与 Steer 的区别、可唤醒等待及父子持续协作。该方案的生产路径已实施，相关生命周期和投递边界以新方案为准；实现落点及最新验收记录见该文第 17 节。

## 0. 首要设计原则：从目标推导模型

### 0.1 合理性优先于迁移便利

从能力、身份、作用域、执行与生命周期的目标语义出发，推导最小且自洽的模型。旧实现提供需要理解的行为和迁移成本，不决定新模型的概念、类型、命名、目录或控制流程。

方案比较的优先顺序是：语义正确与约束完备、模型一致性、概念数量和组合能力、使用体验，最后才是迁移工作量。合理的整体替换、调用链调整和数据结构重建都可以接受，不能为了少改代码把旧问题封装进新接口。

当前文档中的工具对象、执行器、资源、作用域、owner 与请求快照同样需要论证。发现反例或更简洁的等价模型时，先修订设计，再更新迁移计划；不以维护上一版方案为目标。

### 0.2 简洁、优雅与通用的可检验含义

- **简洁**：用尽可能少的独立概念表达目标，减少重复状态、隐含前提与例外。评价整个模型、调用代码、错误处理和运维行为的总复杂度，不能只比较 trait 行数或文件数量。
- **优雅**：能力声明、执行位置、实例身份、调用归属和资源生命周期各有清楚边界；同类操作遵守同一规律，合法状态容易表达，不合法组合难以构造。
- **通用**：不同来源的能力通过组合接入；新增一个具体工具、协议或资源实现时，已有继承、调度、日志和关闭规则继续成立。
- **面向未来**：为已经能描述的变化保留自然的扩展方向，同时让当前普通函数工具足够直接。没有具体语义差异的接口、层次或配置不能仅凭“以后可能需要”存在。

将复杂度移动到万能 `ToolContext`、全局 manager、大量标志位或来源分支中，不算简化。抽象的边界必须与所有权、语义或变化方向一致。

### 0.3 先确定约束，再选择表达方式

以根树 `R` 的规范工具池 `I_R` 和 agent `a` 的视图 `V_a` 描述基本关系：

```text
I_R : ToolId -> 唯一工具实例
V_a ⊆ dom(I_R)

默认派生时：V_child = snapshot(V_parent)
显式限制时：V_child = snapshot(V_parent) ∩ restrictions

对所有被继承的 t：
    resolve(parent, t) 与 resolve(child, t) 是同一对象

调用：invoke(I_R[t], arguments, context_of_actual_caller)
```

视图表示能力范围，对象身份由规范池决定；本次模型支持与撤销策略进一步约束实际可调用范围。普通曝光变化、权限撤销和对象替换是不同操作，不通过同一段可变列表逻辑混在一起处理。

模型请求快照应从这些关系推导出来：编译出的声明与客户端执行绑定来自同一批实例，provider 执行的能力也具有明确的协议绑定。它不是第二个可独立变更的注册表。

形式化关系用于明确要证明的性质，不意味着测试样例就等价于数学证明。实现应结合类型与构造入口、状态迁移、并发顺序论证和性质测试，说明这些关系为什么在失败、取消与并发情况下仍然成立。

### 0.4 每个抽象的必要性检查

| 候选抽象 | 必须回答的问题 |
| --- | --- |
| `Tool` 与执行器 | 能否统一可执行能力与 provider 能力，同时避免无意义的方法和非法状态？执行器是否需要独立复用？ |
| 资源生命周期 | 能否直接表达“一份长期资源支持多个能力”？生命周期归属是否已经可以由更小的所有权模型表达？ |
| 工具视图 | 是否只表达可见范围与授权，避免重复存放工具实例或运行状态？ |
| 请求快照 | 是否确实消除了声明与执行不一致，且没有引入另一套事实来源？ |
| `AgentScope` / `ToolContext` | 每个字段属于谁、能存活多久、允许修改什么？能否通过更窄的能力接口表达？ |
| runtime 与 owner | 所有权和关闭权是否由构造关系保证？是否存在可以删去的重复管理层？ |

无法说明职责、独立变化原因或被其排除的错误状态的类型，应合并或删除。源代码目录按最终模型组织，不要求与旧文件一一对应。

### 0.5 使用反例检验扩展能力

至少用以下场景审视模型，避免只围绕已有 Rust 函数和 MCP 实现优化：

1. 一个持久连接提供多个能力，父子 agent 并发调用并共享外部状态。
2. 同一工具对象根据显式作用域操作不同资源会话，调用者的计划、问题和图像上下文保持独立。
3. provider 原生声明分别由客户端执行、provider 执行，或在同一回合中混合出现。
4. 长任务产生进度、中间结果、取消和最终结果，不能只用“一次函数返回”推导生命周期。
5. 后续新增 HTTP/RPC 执行器或新的 provider adapter，核心继承与所有权规则保持不变。
6. 可恢复资源重建底层连接：工具对象身份、service 管理身份和外部连接代次分别表达。相同工具实例不意味着网络连接永远不能更换；是否恢复、能否保留状态、是否允许重试属于明确策略。

这些场景用于检验组合能力，不要求本次把所有未来功能实现出来。已有“不自动恢复”等首版策略不能反过来限制模型表达恢复的能力。

### 0.6 设计收敛与评审方式

先写目标与约束，再提出候选原语，说明派生关系，检查并发和失败反例，最后尝试删减抽象。评审同时验证两件事：所有目标是否都能被一致表达，以及是否还能删掉一个概念而不损失语义。

分阶段实施只安排工程验证与切换顺序，不是拆分目标模型的理由。临时适配必须有删除条件；不得为了让中间阶段容易通过而固化第二套身份、生命周期或调度规则。

完整性以明确的目标和性质为验收依据。“完美”落实为持续寻找矛盾、例外、重复状态和不必要概念；发现这些问题时愿意重构整个方案，不以当前实现规模为障碍。

## 1. 推演结论与适用范围

本方案从初版进一步收敛为四个语义原语：**工具对象、受管理资源、agent 作用域、一次调用**。协议绑定、请求计划、可见视图和运行时索引是这些原语的派生结构，不再各自建立另一套工具身份或生命周期。

已使用 Python 标准库完成有限状态探索、负对照与对象/视图成本实验。完整方法、边界、最短反例及成本推导见 [推演报告](experiments/tool-runtime/README.md)，机器结果见 [results.json](experiments/tool-runtime/results.json)。本轮 11 个正向配置穷尽 13,196 个可达状态、34,342 条迁移，20 个负对照全部找到反例；这不等价于无限状态证明或 Rust 实现证明。

相较初版的实质变化：

- 用不可变的具体 `Tool` 对象与实现枚举替代工具行为 trait 和额外登记包装；差异行为只由执行器及资源实现承担。
- 生命周期 `start` 返回这一代的资源值，`close` 消费该资源值，减少资源对象内部与管理器重复维护初始化状态。
- 子级作用域共享父级的不可变视图快照，独立修改，不在 fork 时遍历复制全部工具。
- 一次调用持有实际工作租约，取消等待不会提前释放仍在执行的工作。
- 在最终进入 I/O 的线性化点再次检查准入与授权，覆盖资源启动、排队等异步等待后的撤销。
- 不为关闭期间完成启动额外建立 cleanup-only 资源状态；统一准入门与活动工作追踪共同保证安全。
- 关闭超时返回不完整报告并保留监督责任，不能将未完成清理包装成成功。

本方案覆盖 Rust 函数、MCP、provider 执行能力、provider 定义的客户端能力及长期资源。不在本次实现通用插件 SDK、分布式 agent 调度或任意资源依赖图。`dolores-server` 保持 lib，宿主在 apps 中启动与退出，工具核心不依赖 HTTP、Tauri 或窗口生命周期。

## 2. 四个原语与不变量

| 原语 | 唯一职责 | 不承载的状态 |
| --- | --- | --- |
| `Tool` | 稳定能力身份、描述与实现选择 | 某个 agent 的会话、模型上下文和活动调用 |
| `Resource` | 被管理的长期资源及其代次 | 工具曝光范围、某次调用归属 |
| `Scope` | agent 的能力范围、调用身份来源和局部服务 | 另一份工具实例池或资源生命周期 |
| `Invocation` | 一次工作的固定绑定、归属、预算、取消与结果 | 可变的全局工具查询或新的共享资源所有权 |

根树内部的 `ToolDomain` 提供规范池、资源管理和工作监督。它是根所有权的实现，不是新的工具种类。唯一 owner 由根树监督者持有，普通作用域只有使用能力。

```mermaid
flowchart TD
    O[根 owner 与工作监督] --> T[规范工具对象]
    O --> R[资源管理单元与具体代次]
    P[父 Scope] -->|fork| C[子 Scope]
    P --> V[共享不可变视图快照]
    C --> V
    P --> I[父 Invocation]
    C --> J[子 Invocation]
    I -->|固定绑定| T
    J -->|固定绑定| T
    I -->|资源租约| R
    J -->|资源租约| R
```

必须成立的性质：

1. 在同一 `RuntimeId` 内，一个 `ToolId` 对应唯一 `Arc<Tool>`；不能用同名新对象替换。
2. 默认派生完整继承父视图，父、子、孙级和恢复 agent 的相同工具可用 `Arc::ptr_eq` 验证。
3. 作用域普通曝光变更互不影响；授权撤销与曝光变更是不同操作。
4. 工具与资源实例独立于调用者；调用必须使用实际调用者的上下文和会话。
5. 声明、名称解析和执行绑定来自同一请求计划，执行时不重新查可变 registry。
6. 准入登记与关闭有统一线性化顺序；成功关闭不越过启动、worker 或关闭 hook。
7. 执行方与 wire 编码独立；provider 执行不会误入本地执行器。
8. 进程重启或根域重建创建新 `RuntimeId`；不声称恢复原内存对象或外部状态。

provider 内部资源由其协议决定。共享本地 provider 工具对象不自动证明远端也共享搜索、浏览器或沙箱会话。

## 3. Tool：稳定对象与实现变体

接口形状如下，省略 builder、错误和 codec 的具体实现：

```rust
pub struct Tool {
    metadata: ToolMetadata,
    implementation: Implementation,
    resources: Arc<[ResourceKey]>,
}

enum Implementation {
    Client {
        contract: ClientContract,
        executor: Arc<dyn ToolExecutor>,
        policy: ExecutionPolicy,
    },
    Provider(ProviderCapability),
}

#[async_trait]
pub trait ToolExecutor: Send + Sync + 'static {
    async fn execute(
        &self,
        args: serde_json::Value,
        call: &Invocation,
    ) -> Result<ToolOutput, ToolError>;
}
```

`Tool` 不要求实现一个返回 schema、名称、策略、生命周期等大量方法的 trait，也不提供会把同一身份复制为新实例的 `Clone`。规范池直接保存 `Arc<Tool>`，无需再套一层同身份的 `ToolEntry`。

`ClientContract` 表达普通函数 schema 或已知能力语义，例如客户端桌面控制；它不固定该能力在某个 provider 上必须使用 function 还是 native 编码。`ProviderCapability` 描述类型化的服务端能力，首个实现为搜索。具体版本、字段、wire name 与 codec 留在 provider adapter。

| 能力 | 可能的 wire 编码 | 执行方 |
| --- | --- | --- |
| Rust / MCP 普通工具 | Function | Client |
| 已知客户端能力 | Function 或 Native，以 adapter 支持为准 | Client |
| Provider 内置能力 | 由 adapter 的已验证协议决定 | Provider |

抽象上编码和执行方正交，不代表任意 API 都支持全部组合。声明格式不能决定谁执行。`Provider` 变体没有空执行器，`Client` 变体必须有可用执行器。

资源依赖也是独立维度，放在工具公共数据中。客户端纯函数和 provider 搜索都可没有资源，MCP、浏览器以及 provider 托管的持久会话都可引用受管理资源。不能因为执行发生在 provider 就绕过资源租约，也不能把资源拥有者与实际动作执行方混为一谈。

`ToolMetadata` 是名称、说明、逻辑来源、分组、图标和能力要求的唯一事实来源。MCP 身份使用 server id 与原始远端工具名；wire 名称不能反推逻辑身份。实际 provider 与协议版本属于请求绑定。

注册必须拒绝不同对象占用同一 `ToolId`、规范名或冲突别名。历史别名只用于受控解析，不得使未曝光能力绕过请求计划。

普通工具保持直接：

```rust
builder.register(
    Tool::function("read_file", read_file)
        .description("读取工作区文件")
        .policy(ExecutionPolicy::read_only()),
)?;

builder.register(Tool::provider(ProviderCapability::web_search(options)))?;
```

函数参数通过 `Deserialize + JsonSchema` 类型化，辅助层生成 schema 和参数错误；MCP 保留动态 JSON Schema。复杂工具只需提供执行器，不被迫实现另一套元数据方法。

## 4. Resource：管理配置与资源代次

```rust
#[async_trait]
pub trait ResourceSpec: Send + Sync + 'static {
    type State: Send + Sync + 'static;

    async fn start(&self, ctx: &StartContext)
        -> Result<Self::State, ResourceError>;

    async fn close(&self, state: Self::State, ctx: &ShutdownContext)
        -> Result<(), ResourceError>;
}
```

`ResourceSpec` 保存资源的固定配置与创建/释放算法。`ResourceCell<R>` 管理其状态机，`ResourceHandle<R>` 是工具持有的共享句柄，`ResourceLease<R::State>` 是一次使用的凭据。注册表需要的类型擦除在内部完成，不让每个工具重复处理 `Any`。

纯函数没有资源。一个 MCP client、终端管理器或浏览器可以支撑多个 `Tool`。所有工具引用同一个资源 handle，但仍具有各自稳定的能力身份。

远端资源也使用相同的所有权模型：具体驱动按其协议创建、租用和释放远端会话。若 provider 仅在模型响应中分配资源，adapter 必须把取得的标识与后续任务登记到受监督生命周期；不宣称所有 provider 都提供可控制的释放接口。

区分三种身份：

- `ToolId`：能力身份，父子继承相同工具对象。
- `ResourceId`：管理单元身份，根域内唯一。
- `ResourceGeneration`：一次启动产生的资源值，恢复时可递增。

`start -> State` 避免把实际资源藏在工厂的“初始化与否”字段中。管理单元唯一发布资源值；租约绑定具体代次，执行中不重新取当前连接。`close` 消费对应的资源值，不能在仍有使用租约时执行。

租约内部状态不公开为任意可克隆的 `Arc<State>`；执行器通过调用上下文借用资源。资源实现不得将未登记的后台工作或可继续使用的裸连接逃逸出监督范围。Rust 类型与具体驱动仍需验证这个契约。

### 4.1 启动、失败与恢复

- 默认惰性启动，可明确预热。同一代启动共享一个受监督任务，最多创建一个资源值。
- 创建 promise 在池锁中原子登记，实际 I/O 在锁外执行。
- 启动任务归根监督者，任一调用者取消自己的等待都不会取消其他等待者的启动。
- 部分初始化由驱动在返回错误前收尾，或将未完成清理登记到监督者并报告。禁止裸后台任务和把失败 future 丢弃当作已清理。
- 启动、超时和 panic 的等待者都必须被唤醒；不允许永远停在无人负责的 starting。
- 首版可以禁用自动恢复，但这属于策略，不是模型表达能力的限制。

显式恢复先阻止该资源的新租约，等待或取消旧工作，收尾旧代次，再启动新代次。工具对象与资源管理身份不变。旧调用不被迁移到新连接，未确认外部结果不自动重放，迟到事件仍指向原调用和代次。

资源声明或状态无法满足连续性要求时报告不可恢复；不能因为连接重新建立就宣称原浏览器、终端或远端状态完整保留。配置默认在根域创建时固定，配置热换需要独立语义，首版不实现。

### 4.2 生命周期状态来自实际工作

根准入状态与资源状态分开：根域决定是否接受工作，资源单元描述该代资源处于未启动、启动中、可用、关闭中或已结束等阶段。错误属于对应阶段的结果，不另外复制一套“可用/不可用”真值来源。

根域进入 draining 后，之前被监督的启动仍可能得到资源值。此时调用准入已经关闭，资源值只等待统一收尾，不需要专用 cleanup-only 阶段。将资源置为 ready 不等于开放整个根域。

同代 close hook 最多执行一次，重复关闭请求等待同一结果；“关闭已开始”不是“关闭已完成”。未启动资源不执行资源 close hook。最后一个 `Arc` 消失时的 `Drop` 仅作兜底，正常路径等待显式异步清理。

## 5. Scope：完整继承与独立可见性

```rust
pub struct Scope {
    id: ScopeId,
    domain: Arc<ToolDomain>,
    view: RwLock<Arc<ViewSnapshot>>,
    services: AgentServices,
}

impl Scope {
    pub fn fork(&self, options: ChildScopeOptions) -> Result<Arc<Scope>>;
    pub fn prepare(&self, target: &ModelBinding) -> Result<RequestPlan>;
}
```

fork 新建独立的 scope 和视图句柄，先克隆父不可变 `ViewSnapshot` 的 `Arc`，不遍历全部工具。一次编辑构造新快照并只替换当前 scope 的句柄。snapshot 中只保存能力范围和发现权限，不持有另一套资源管理状态。

普通 scope 句柄 clone 仍表示同一个 agent；fork 才创建新的 agent 归属。子构造入口必须接受父 scope 派生的句柄，不接受 builder。根创建入口独享工具和资源装配能力。

规则：

1. 默认完整继承创建时父视图中的工具及发现权限，派生深度不改变对象身份。
2. 普通加载/隐藏影响当前作用域，不回写父子。以后加载相同能力仍从规范池取原对象。
3. 显式限制只取交集；现有 allowed-agent-kind 等策略映射为明确限制，不按 AgentKind 重新建工具。
4. 恢复 agent 同样 fork；避免递归恢复等限制由调用方明确传入。
5. 权限撤销走当前授权覆盖层，按定义影响相应分支或整棵树，不能等同于普通 hide。
6. 不同模型重新编译请求声明，不更换工具实例。不支持能力产生原因，不能静默删除或重建替代工具。
7. 单轮结束、子 agent 返回、窗口收起、托盘与客户端断线不关闭共享资源；根 owner 生命周期跨多轮输入。

根配置中的 `${workspace}`、`${session_dir}` 在根作用域解析一次。子 agent 私有目录通过调用参数和归属传递，不能为切换环境重启共享 MCP server。

### 5.1 调用相关状态只能来自实际 scope

| 业务状态 | 归属 |
| --- | --- |
| 计划、用户问题、会话日志、run | 实际调用所属 session |
| 上下文、图像可见性、context reset | 当前 agent |
| 私有附件、临时目录、调用记录 | 当前 scope 与 invocation |
| MCP 会话、PFS 进程、浏览器等 | 受管理资源 |
| 规范工具对象与资源配置 | 根域 |

`update_plan`、`request_user_input` 不再捕获根会话或某个父上下文。`subagent` 从实际调用者创建子会话，孙级父 id 指向真正父级。对话搜索显式表达 current/root scope，不能通过构造时捕获 id 隐含决定范围。

共享工具不能保存包含自身的 registry、整个 Scope 或 AgentManager；从调用获得窄化能力，必要时使用 Weak。根索引与控制入口避免 `domain -> tool -> manager -> agent -> domain` 强引用环。

## 6. Invocation：固定绑定与实际工作所有权

`Invocation` 包含固定工具引用、调用归属、输入、deadline、取消状态、记录器和所需资源租约。执行器获得只读调用能力，不获得任意修改整个域的句柄。

区分：

1. **计划**：请求声明编译完成，不拥有正在执行的工作。
2. **准入**：原子检查根门并登记调用 ticket，从此由监督者拥有工作。
3. **排队/启动等待**：可取消自己的等待；共享启动仍归资源所有者。
4. **开始执行**：在进入实际 I/O 的提交点，再次检查授权、根门和取消。
5. **收尾**：worker 实际结束后释放租约并提交结果。

第 4 步与权限撤销有明确的线性化先后。撤销先发生则阻止开始；开始先发生则按活动调用的取消策略处理，不能宣称能撤销已经发生的外部副作用。锁不跨越实际 I/O。

“用户不再等待”“请求取消”“底层工作已结束”是三个事实。调用者 future 退出不删除实际 worker 的 ticket；取消前尚未开始 I/O 的等待可直接收尾，已经开始的工作必须等确认结束、强制终止或报告结果未知。

进度和最终结果都使用固定的 scope/run/request/invocation 身份，资源相关事件再携带代次。禁止迟到事件按当前工具名重新查找目标。取消请求是状态注记，不直接伪装成外部操作已停止。

首版 `ToolOutput` 支持文本、JSON、内容块及 runner 控制动作。第 16 节修订为复用 SDK 的结构化模型输出，将上下文动作独立组合，避免两种职责混在同一个输出枚举中。长任务通过调用记录器发布进度，不能从“一次 execute 返回”推导资源生命周期。

## 7. 请求计划与 ProviderAdapter

`RequestPlan` 是一次编译的不可变值，包含目标模型绑定、view revision、工具声明、客户端 dispatch、provider 调用绑定与不可用原因。它保存实际 `Arc<Tool>`，不是可独立修改的第二个 registry。

```text
Scope + ViewSnapshot + ModelBinding
  -> ProviderAdapter.compile
  -> RequestPlan
       - declarations
       - client bindings -> original Arc<Tool> + codec
       - provider bindings -> original Arc<Tool> + protocol metadata
       - unavailable reasons
```

执行只认这次计划。普通 hide、后续 load 不改变已经发出的绑定；权限撤销、根门和取消仍在最终执行点检查。名称、别名和 codec 冲突在编译时失败。

adapter 根据 provider 实现身份、API 协议、模型配置和已验证能力决定支持情况，不能把“兼容某 API”当成支持全部内置工具。原生类型版本、字段、wire name、输入输出 codec 留在 adapter，不散入通用调度。

计划编译可以产生引用资源的声明模板。真正发出模型请求前，监督者取得所需代次租约，再将绑定的资源标识填入模板；不能在等待资源后重新选择工具或读取另一份可变声明。租约覆盖对应请求与续传所需的实际工作，provider 内部执行也遵守该规则。

搜索的 `Local/Native/Auto` 在编译时选择规范池中的现有实例，决定对本请求固定。显式 Native 不支持则报错；Auto 只在请求发出前选择后备。已经开始的原生调用失败不自动再执行本地搜索。

`tools`、工具选择及并发声明由编译器统一生成。`additional_params` 不能通过最终 JSON merge 覆盖这些保留字段；相关配置校验时提示使用类型化选项。

### 7.1 Provider 执行与续传

- Client 绑定进入本地 dispatcher；Provider 绑定只由 adapter 记录远端执行，不合成本地 tool result。
- adapter 标准化最终完成、等待客户端结果、需要 provider 续传、预算耗尽、取消和失败。
- 完成不以“没有本地调用”判断；续传计入 turn、token、时间和费用预算。
- 混合响应保留原始块顺序，补入对应客户端结果，再按协议继续。
- 协议历史与展示投影分开持久化。原始 response item、opaque 数据、引用索引和协议绑定不能由 Markdown 重建。
- 已经收到执行或部分响应后，不能盲目重发整个请求。恢复取决于 adapter 已验证的协议契约。
- SDK 无法无损表达的受支持事件由局部协议层处理，不能把 `Unknown` 打日志视为实现完成。
- 模型/provider 切换验证历史可重放范围，不兼容内容走明确的 epoch/转换边界，保留历史查看能力。

这些契约需要官方协议和真实/模拟夹具验证。本轮编码模型只验证执行位置独立性，不验证某个具体 API 的 wire 行为。

## 8. 动态 MCP 加载与卸载

MCP 保留 stdio、Streamable HTTP、旧 HTTP+SSE、内存 command server 四种形态。`Command` 是 server 实现，不新增另一套直接命令执行模型。

根域内按 server id 与固定配置 revision 登记唯一资源；全局目录探测与执行连接分开。探测短生命周期 client 不成为 agent 的共享执行会话。

加载步骤：

1. 当前 scope 检查发现权限和配额，在外部分配前原子预留连接名额。
2. 原子安装或取得规范构建 promise，锁外建立连接、取得声明。
3. 验证 schema、选择工具、名称冲突、配置版本和大小限制。
4. 规范池对每个 ToolId 只发布一个 `Arc<Tool>`；已有对象返回原对象。
5. 持久化该 scope 展示所需元数据，再原子提交整批曝光与 revision。
6. 失败释放未使用预留，不留下半套视图；已分配资源由监督者负责收尾。

单 agent 曝光与根域资源配额分别计算，不通过截断完整继承来满足配额。并发检查和计数提交不能拆成“先看有无、之后再加”。目录、数据库失败和 schema 漂移还需要额外组合验证。

unload 只隐藏当前作用域工具；其他作用域和已编译请求保持原对象。资源读取/订阅也遵守当前 scope 的曝光范围。首版不自动驱逐根域中未曝光资源；卸载不承诺立即释放连接名额，重新加载仍取原实例。

树级主动回收与恢复需要证明无活动租约、保持工具对象身份，并明确外部状态变化。不能把删除最后一个曝光项等同于关闭连接。

旧 SSE 的连接/请求超时、事件流清理、断线失败传播继续保留，不引入隐式重放。认证信息只在资源解析与凭证存储边界处理，不进入公开 revision、日志或事件。

## 9. 调度与无环预算

调用顺序、并发和资源协调从操作语义决定，旧批次或 barrier 只是待审视的实现方式。

- 同一响应结果按模型顺序落盘，实际执行可在有界并发下进行。
- I/O 预算、service 并发、终端/页面/桌面互斥、文件读写冲突共享于根域。
- 多资源键采用固定获取顺序，取消排队时释放已经取得的许可；无法可靠确定路径时采用保守协调。
- 编排调用等待子 agent 时不占子级所需的 I/O permit 或资源锁。
- 派生名额满额时非阻塞返回容量错误；不能让已占名额的分支继续等孙级名额。
- 深度与活动子级数量是显式策略，不能通过新建一个缺少 subagent 的 registry 实现限制。
- 如保留 barrier，其语义只覆盖当前 agent 响应中的前后调用，不锁住整棵树。
- 同步锁只做短提交，不能跨网络、子进程或 await。

执行预算覆盖排队、资源等待与实际执行；共享启动有自己的截止时间。初始容量可以用 I/O 16、活动子级 4、深度 3、MCP 连接 5、单视图工具 64、根工具 256、单加载 schema 256 KiB 作为验证起点，不把这些数值当成模型定律。

资源级并发安全不是 `Send + Sync` 能证明的性质。驱动仍需给出具体的状态冲突和终止契约。

## 10. 根所有权与关闭结果

唯一根 owner 由 agent 树监督者持有，子 scope 只有使用与分支取消能力。关闭权不依赖最后一个工具 Arc 被释放。

正常关闭：

1. 关闭根准入门，停止新 run、fork、load 和调用。
2. 通知 runner 不再发下一轮请求，并发出协作取消信号。
3. 在共同截止时间内跟踪模型请求、工具 worker、共享启动及资源子任务的真实结束；取消信号本身不代表外部副作用已经停止。
4. 无活动使用者后，每代资源执行一次异步 close，等待其结果。
5. 汇总成功、失败、强制终止与未确认状态，再发布 `ShutdownReport`。

所有工作共用宿主传入的绝对 deadline，不为每个资源重新计时。Sidecar 当前 5 秒预算覆盖调用与资源清理。TUI 入口目前仍为空实现，后续宿主接入时使用同一库级关闭契约。

超时可以停止等待并返回不完整报告；未结束工作进入受监督隔离，不回报成功。监督者继续持有任务、资源和 root 身份；不能通过删除根索引或自动重建同会话来掩盖旧工作仍在运行。

当驱动具备进程终止或连接关闭能力时执行该能力，记录是否实际完成。对永不响应且无终止手段的外部操作，不承诺“有界成功清理”；这是环境限制，不能由一个额外状态标志解决。

actor 只能在收尾完成或监督责任明确转移后终止。`Application::shutdown`、`AgentManager::stop/stop_all`、Sidecar 与 TUI 统一走这条路径。根初始化、登记失败、panic 和用户取消等待也不能绕过监督责任。

## 11. 持久化、事件与多端

内存的工具对象、资源值、租约与 scope 不序列化为可恢复实例。配置、凭证、会话日志、展示目录和协议历史按各自所有权持久化。

统一调用记录包含 scope/session/agent/run/request/invocation、ToolId、执行位置、进度、最终结果、时序与实际 provider 信息。资源事件包含代次；provider 只给聚合结果时不虚构中间阶段。

轻量广播延续“先连接 WebSocket，后第一次查询”的流程。工具目录、视图、资源和调用记录变更只广播类型、身份和 revision；客户端按事件重新查询，重连后补查，旧 revision 不覆盖新数据。参数、结果、opaque 内容与完整引用不塞进通知。

server 增加 `get_tool_runtime_state` 查询，展示可见能力、不可用原因、资源状态、视图 revision 和不完整关闭原因。查询状态不启动资源。现有工具详情、图标目录、Markdown 选区复制与整条复制继续可用，原生搜索补充引用投影。

错误区分参数、未曝光、撤销、不支持、启动、排队、执行、协议、取消、未知外部结果与关闭失败。敏感 header、token、完整解析配置和 opaque 内容不进入普通日志。

历史会话和有效 MCP manifest 不因内部重构清空。旧内部 trait、构造器、表结构或目录允许整体替换；只在确有切换价值时使用有删除条件的临时适配器。

## 12. 当前代码迁移定位

本节仅定位替换入口，不决定新模型结构。

| 现有入口 | 必须改变的构造或职责 |
| --- | --- |
| [handler / registry](../crates/dolores-infra/src/tools/core/handler.rs) | 工具数据、执行器、规范池、请求计划分离，删除重复身份包装 |
| [ToolSet](../crates/dolores-infra/src/tools/toolset/mod.rs) | 仅根装配，删除按 AgentKind 重建工具的路径 |
| [factory](../crates/dolores-infra/src/agent/factory.rs) | 根创建与 scope 派生入口分开 |
| [subagent](../crates/dolores-infra/src/tools/subagent/mod.rs)、[recovery](../crates/dolores-infra/src/agent/recovery.rs) | 从实际父 scope fork，不能重新配置工具 |
| [execution](../crates/dolores-infra/src/agent/execution.rs) | 消费 RequestPlan 与 Invocation；不临时创建多模态工具或迟查 registry |
| [plan](../crates/dolores-infra/src/tools/agent_plan.rs)、[input](../crates/dolores-infra/src/tools/agent_input.rs) | 删除捕获的父会话与上下文，从当前调用取得 |
| [MCP](../crates/dolores-infra/src/tools/mcp/runtime.rs)、[discovery](../crates/dolores-infra/src/tools/discovery/tool.rs) | 规范构建 promise、资源管理与 scope 曝光分开 |
| [PFS](../crates/dolores-infra/src/tools/pfs/runtime.rs) | 具体资源值纳入 ResourceSpec，统一 sweeper/进程收尾 |
| [manager](../crates/dolores-infra/src/agent/manager.rs) | 监督真实工作，先收尾或移交责任，后终止 actor |

建议模块按职责分为 `tools/{tool,executor,resource,scope,invocation,plan,policy}`、`model/tools/{adapter,protocol,replay}` 与 agent 树监督。具体文件根据代码量合并或细分，不保留一层空转发。

依赖方向为：agent 编排使用工具域，工具依赖窄化调用能力，adapter 编译协议，server 映射 DTO 与事件，apps 管理宿主退出。具体工具不能反向强持有包含自己的整个 agent 系统。

## 13. 实施次序与证明义务

1. **模型与构造入口**：实现 Tool 值、typed function adapter、规范池和 scope fork；审视 public API 是否仍有可删除包装。用 Rust 身份测试覆盖多层与恢复 agent。
2. **调用归属**：一次性迁移 plan/input/image/subagent 等捕获状态；建立 RequestPlan 和固定绑定，避免双轨构造存活。
3. **资源与监督**：实现 ResourceSpec、typed lease、Invocation ticket、共享启动、异步关闭结果和隔离；在真实锁/actor 上验证线性化点。
4. **动态与调度**：迁移 MCP 所有传输、配额事务、曝光、资源读取、I/O 与子级预算；验证取消、驱动失败与资源锁顺序。
5. **协议与历史**：落地至少一个真实 provider 搜索 adapter；完成原生客户端执行、混合续传、原始历史、参数边界和模型切换。
6. **多端与清理**：查询/轻量通知/展示适配、正常退出与异常路径验证，删除旧 trait、构造器和临时桥接，更新关联文档。

阶段只安排验证与切换顺序，不能因此固化一个不合理的中间抽象。必要时可以同时替换较大调用链。

本轮 Python 不能替代的检查：

- 规范池、授权、准入与撤销的真实并发提交顺序。
- 多资源获取、数据库回滚、schema 漂移、任务 panic 与部分初始化。
- OS 子进程、WebSocket/HTTP/SSE、PFS sweeper 的真实关闭与结果未知处理。
- SDK 原始块、引用、停止原因与续传的协议级夹具。
- PC/手机订阅顺序、重连补查、旧响应覆盖，以及既有详情/复制/气泡行为。

现有 [MCP 方案](unified-mcp-tool-refactor-plan.md)、[并行调用方案](parallel-tool-calls-plan.md)、[图标来源方案](tool-origin-icon-catalog-plan.md)、[run/计划方案](run-aware-conversation-and-plan-lifecycle-plan.md)、[server 方案](sidecar-server-refactor.md) 作为已实现行为与迁移资料；与本次目标模型冲突的内部结构以本方案为准。

## 14. 验收与当前结论

模型验收：四个原语各自有必要性，派生结构不增加重复身份或生命周期；任何类型都可以在不损失语义时继续合并。未来 HTTP/RPC、长期进度和资源恢复不得依靠破坏继承约束接入。

功能验收：父子严格同实例、局部上下文不串用、请求执行一致、资源共享且关闭有责、动态加载唯一、取消不冒充收尾、native 不误执行、多端通知仍轻量。

证据验收：模拟可复现，负对照能找到反例；Rust 构造、并发和协议测试逐项兑现证明义务；没有把有限枚举称为完整形式化证明，也没有用行数、状态数或任意分数宣称模型绝对最优。

V2 首版已完成生产调用链替换，并通过 Rust 并发/协议夹具和 Sidecar 浏览器回归。测试提供当前约束下的实现证据，不构成无限状态证明；新的反例仍可推动修改具体表达。


## 15. 实现记录（2026-10-21）

### 15.1 代码与构造边界

| 职责 | 实现 |
| --- | --- |
| 不可变工具值、typed function、Client/Provider 与 native client contract | [tool.rs](../crates/dolores-infra/src/tools/tool.rs) |
| 单次启动、typed lease、消费式关闭、panic 唤醒 | [resource.rs](../crates/dolores-infra/src/tools/resource.rs) |
| COW 视图、分支授权、实际调用者与派生预算 | [scope.rs](../crates/dolores-infra/src/tools/scope.rs)、[ToolView](../crates/dolores-infra/src/tools/core/registry.rs) |
| 不可修改的请求声明与执行绑定、跨 scope 拒绝 | [plan.rs](../crates/dolores-infra/src/tools/plan.rs) |
| 规范池、准入线性化、实际 worker、隔离与 ShutdownReport | [runtime.rs](../crates/dolores-infra/src/tools/runtime.rs)、[invocation.rs](../crates/dolores-infra/src/tools/invocation.rs) |
| 仅根装配、子级直接继承 | [toolset](../crates/dolores-infra/src/tools/toolset/mod.rs)、[factory](../crates/dolores-infra/src/agent/factory.rs)、[subagent](../crates/dolores-infra/src/tools/subagent/mod.rs)、[recovery](../crates/dolores-infra/src/agent/recovery.rs) |
| MCP 根池、共享构建与 scope 原子曝光 | [MCP runtime](../crates/dolores-infra/src/tools/mcp/runtime.rs)、[discovery](../crates/dolores-infra/src/tools/discovery/tool.rs) |
| 惰性 PFS、FFF 资源 | [PFS](../crates/dolores-infra/src/tools/pfs/mod.rs)、[FFF](../crates/dolores-infra/src/tools/base/search.rs) |
| Provider 编译、停止原因、端点重放边界 | [model/tools](../crates/dolores-infra/src/model/tools/mod.rs)、[replay](../crates/dolores-infra/src/model/tools/replay.rs) |
| 原始响应持久化、续传、调用归属与取消 | [execution](../crates/dolores-infra/src/agent/execution.rs)、[manager](../crates/dolores-infra/src/agent/manager.rs) |
| 与等待者独立的最终结果、只读展示补全 | [ToolInvocationData](../crates/dolores-infra/src/database/model/tool_invocation.rs)、[展示补全](../crates/dolores-server/src/application/tool_invocations.rs) |
| 只读状态 API、轻量广播、引用投影 | [sessions API](../crates/dolores-server/src/api/sessions.rs)、[events](../crates/dolores-server/src/api/events.rs)、[projection](../crates/dolores-server/src/api/projection.rs) |
| Web 订阅后查询、重连与 revision 防倒退 | [ToolRuntimePanel](../apps/sidecar/src/features/sessions/ToolRuntimePanel.svelte) |

旧 `ToolHandler` / `ToolRegistry` / MCP binding 层已删除，所有本地工具执行均经过同一请求绑定和调度路径。普通函数用 `Tool::function(name, description, function)` 创建，参数类型实现 `Deserialize + JsonSchema`；复杂执行器只实现 `ToolExecutor::execute`。动态 MCP JSON Schema 保留原样，省略 `properties` 的合法 object schema 也不会被误读成参数简写。

子 Agent 和恢复 Agent 从实际父 scope 派生。默认继承同一批 `Arc<Tool>`；恢复分支显式排除递归恢复和继续派生。计划、问题、图像上下文与子会话归属使用实际调用者。工具不再持有强 `AgentManager` 引用，恢复控制器也使用 Weak，避免管理器与 Agent 相互持有。

资源租约检查管理对象指针、ResourceId 与类型，不能只凭相同字符串 ID 借到另一个对象的资源。请求计划字段只读，并绑定生成它的 scope；不能拿父级计划向另一个作用域发起调用。普通 hide 不改变已生成计划，撤销仍会在最终执行提交点生效。

### 15.2 资源、监督与服务退出

- 终端、FFF 索引和 MCP 连接按需启动；状态查询不初始化它们。一个 MCP 服务暴露的全部工具共享连接，父子同时加载只有一个规范构建。
- MCP stdio、Streamable HTTP、旧 HTTP+SSE、内存 command server 均保留。unload 只修改当前视图；重新加载返回原对象，不重建其他分支的连接。
- 调用者取消等待后，已开始的 worker 继续持有 ticket 和资源租约。根关闭等实际工作与 close hook；截止时间到达则报告不完整，后台监督继续保留原根身份。
- 根 I/O 并发上限 16、活动后代 4、派生深度 3、MCP 执行连接 5。编排等待不占 I/O 或读写协调锁，派生容量不足立即返回错误。
- `CoreService` 使用独立 service scope 监督全局 MCP 目录探测，目录探测连接不混入 Agent 的执行连接。探测等待者退出也不会丢弃清理责任；宿主关闭等待探测工作。
- `Application`、`CoreService`、`AgentManager` 和 Sidecar 共用关闭截止时间。不完整的根保留索引，数据目录切换也不会丢弃它。等待子 actor 退出同样受该截止时间约束。
- 运行时查询展示资源代次、租约、活动及最近调用、关闭错误。最近记录最多 256 条，属于本次进程观测状态；会话日志仍是持久历史，不把该内存窗口当成可恢复实例。
- 实际 worker 结束后，以固定 invocation/request/tool-call ID 将结果写入所属会话的 `tool_invocations`，再释放 ticket。取消等待或关闭超时不丢弃稍后完成的结果。该表是执行审计记录，不恢复内存工具或自动重放外部操作；持久化失败会向等待者返回错误并留在运行时状态中。

### 15.3 协议与历史

首版原生搜索支持官方 OpenAI Responses 的 `web_search` 和 Anthropic Messages 的 `web_search_20250305`。默认保持 Local；Native 无法编译时明确报错，Auto 只在请求发出前决定本地后备。能力被撤销或配置不可用时不会同时关闭两个搜索入口，也不会在原生请求发出后自动重放为本地搜索。

Anthropic 原生客户端声明支持已验证的 computer、bash、text editor contract；wire name 可以不同于规范 ToolId，仍派发到本地原对象。未支持的协议或声明版本展示不可用原因。

模型层使用当前工作区的 Rig 0.45 API。普通完成、客户端调用、provider 续传、长度预算、取消和失败分别处理；特别读取原始 Anthropic `pause_turn`，避免 SDK 将其归一为 Stop 后提前结束。需要客户端结果时先返回对应结果，只有 provider 续传才以原 assistant 尾部继续。

完整响应保留原生块顺序、签名 reasoning、opaque item、调用双 ID、引用和协议绑定。部分失败保存已收到的事件及文本并标记失败/取消，不盲目重发。模型端点切换只投影未来输入，保留原始日志。

`ConversationData::get_epoch` 现在是只读查询，不再通过读取删除未结束的尾部。失败历史由协议重放层处理；用户主动回退仍走显式 `truncate_last`。会话写入器提供 `flush`，runner 返回前等待已有写入，持久化错误向上返回。

取消时返回给模型的“结果未知”记录保留原样。工具卡片与详情查询使用实际 worker 的审计结果补全展示副本；即使结果消息尚未写入，详情也可以通过请求与 tool-call ID 查询最终结果。审计结果提交后广播 `tool_invocation` 身份通知，当前会话主动刷新；通知不携带参数或输出。

`tools`、`tool_choice`、`parallel_tool_calls`、旧 function 字段和请求历史字段不能由 `additional_params` 覆盖。模型的 Local/Native/Auto 选择独立持久化，不因修改其他模型设置丢失。

状态面板先建立订阅再查询，单次最多一个查询，期间收到通知会补查；重连补查，同一 runtime 的低 revision 不能覆盖高 revision。WebSocket 只携带类型、身份与 revision，原始协议数据不进入展示 DTO；引用单独投影为安全的 HTTP(S) 来源链接。

协议依据：[OpenAI web search](https://developers.openai.com/api/docs/guides/tools-web-search)、[Anthropic web search](https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-search-tool)、[Anthropic server tools](https://platform.claude.com/docs/en/agents-and-tools/tool-use/server-tools)。HTTP/SSE 夹具验证真实 SDK 编解码链路，本轮没有调用付费远端模型作 live 验证。

### 15.4 首版明确策略

- 不自动恢复资源、不热换运行中配置、不驱逐未曝光的 MCP 连接；资源代次首版为 1，仍按代次绑定调用与事件。
- 当前根域采用共享读/独占写协调。未知副作用保守串行；没有引入尚未使用的路径锁参数，不声称已经实现逐路径并行写优化。
- 原生 adapter 以明确协议和官方端点启用；第三方兼容地址使用 Auto 时保留本地搜索，Native 明确拒绝。具体模型是否接受其 provider 的工具类型，最终也受 provider 校验。
- 不提供通用 RPC 插件 SDK、任意资源依赖图或自动远端任务恢复。现有公共原语允许后续添加驱动而不改变父子继承。
- TUI 仍只有空入口；本次验证的是 core/server 与现有 Sidecar 宿主。浏览器夹具覆盖窄屏布局，未声称完成 Android 应用适配或真实手机设备验收。

### 15.5 可复现验证

```bash
cargo check -p dolores-sidecar -p dolores-tui --offline
cargo test -p dolores-core -p dolores-server --offline -- --test-threads=1
cd apps/sidecar
npm test
npm run build
node --test tests/browser.test.mjs
```

部分本机环境只有版本化的 lzma/bz2 运行库，链接测试二进制需安装对应开发包或通过 `LIBRARY_PATH` 指向临时链接目录；这不是项目依赖变化。测试进程需要回环端口。用例间串行执行是为了避免旧 Node.js 可执行夹具在并发创建/执行时出现 ETXTBSY；用例内部的并发启动、撤销、加载、关闭和登记测试仍真实并发执行。

重点证据见 [runtime_tests.rs](../crates/dolores-infra/src/tools/runtime_tests.rs)、[协议 HTTP/SSE 夹具](../crates/dolores-infra/src/agent/execution/protocol_tests.rs)、[协议边界测试](../crates/dolores-infra/src/model/tools/tests.rs)、[服务器广播与查询](../crates/dolores-server/tests/server.rs)、[浏览器回归](../apps/sidecar/tests/browser.test.mjs)。

本轮验证：core 235 项，server 单元与集成 27 项，前端单元 103 项、浏览器 21 项，全部通过；Sidecar/TUI 宿主 `cargo check` 与前端构建通过。本机 Node.js 26 的默认隔离报告按文件汇总，本轮另外用 `--test-isolation=none` 展开核对了全部 103 个前端子用例。Python 12 项验证通过，重新生成的状态探索结果与现存 `results.json` 逐字一致。

## 16. Rig 0.45 语义复审后的设计修订

完整依据、当前代码反例、目标数据流和生产验收见 [Rig 0.45 类型模型复审](rig-045-type-model-review.md)。本节及该文档修订前文涉及模型交互的目标；第 15 节仍然只是首版实现与当时验证的记录。

1. 模型消息、来源、typed 调用 ID、完整/部分响应、结构化工具输出及错误优先复用 SDK 类型。采用 SDK `Conversation` 的消息和变更语义，删除 `prompt + history` 双状态与空 user 补造。
2. 流预览、一次 attempt 的事实、宿主下一步决策和可执行调用分开。通过 SDK `partial()` 保留部分响应；参数对象不代表有效调用，进入执行前必须拒绝 malformed/unfinished 调用，并固定原始对象与调用出现次数。
3. 删除 `ok + output` 结果模型及镜像输出变体。工具成功结果组合模型输出与可选上下文动作，动作由实际调用者的 runner 在明确的会话版本及提交边界应用。
4. 模型能力事实、用户工具偏好和生成选项分别表达；planner 与 SDK encoder 使用同一有效事实来源。工具对象保留能力语义，协议编码、native 声明版本及 provider 控制信号由 adapter 拥有。
5. 回放继续复用 SDK 规则，Dolores 只补充明确的端点/账户隔离范围。持久化区分不可变尝试记录与可编辑会话，使用显式存储 codec 版本，删除任意 `ext_data` 形成的重复权威状态。

本次完成了源码复审与 [八项可执行 SDK 探针](experiments/rig-045-semantics/README.md)，尚未将上述模型交互修订替换进生产路径。后续实施仍必须保持父子工具实例相同、资源共享、固定请求绑定和实际 worker 的独立监督责任；现有有限状态探索与首版回归不代替这些新增验收。
