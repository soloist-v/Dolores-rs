# 目标架构实施记录

日期：2026-10-21。主方案：[dolores-target-architecture.md](dolores-target-architecture.md)。

当前完成的是第一批存储内核与会话状态机实现。新代码已经通过真实 SQLite 和 actor 集成测试，现有产品调用链也保持可编译、可回归。模型/工具的新执行链路、服务协议和生产数据切换仍未完成，不能把本批测试当作 I01–I20 的整体产品验收。

## 当前边界

```text
dolores-server ──> dolores-core
       │                ▲
       └────────> dolores-infra
```

- `dolores-core` 只保留业务身份、提交契约、`RunMachine` 和 `SessionActor`。直接依赖为 Rig canonical 类型、Tokio 调度、Serde、Chrono、UUID 和错误/异步 trait 支撑；不依赖 SQLx、Axum、Tauri、MCP 或本地工具实现。
- `dolores-infra` 新增单库 Store、查询、版本化 codec 和工件实现。原 core 中依赖 SQL、文件、进程、模型装配与 MCP 的代码已经物理迁入此 crate。
- 现有 `AgentManager` / `AutonomousAgent` / `ExecutionAgent`、旧数据库与事件路径也暂存在 infra，server 已改为从此位置调用。它们是待替换的产品路径，不是最终 infra 应拥有的业务抽象。
- 新 core 不反向 re-export 这些实现，没有用 façade 隐藏反向依赖。
- 产品仍使用原数据目录布局。新 Store 只打开目标目录的 `data.sqlite3`，不会自动把旧 `data.db` 或 `conversation.db` 当作新库，也不会跨两个运行时双写正式数据。

## 本批已实现

### 身份与提交端口

[identity.rs](../crates/dolores-core/src/identity.rs) 区分 DataSpace、StoreEpoch、HostBootId、Session、Branch、Run、Step、Invocation 和 Command。调用出现位置使用 `(InvocationId, position)`，不占用 provider 的 wire ID。

[commit](../crates/dolores-core/src/commit/mod.rs) 定义 typed 变更、快照、回执、版本条件与失效键。结果直接保留 SDK `CompletionResponse` / `ToolResult`。会话提交端口与 worker 结算端口分开；`SessionWriter` 不可复制，`WorkWriter` 只能结算已授权的 invocation。

命令由应用授权边界提供 principal 与规范化指纹；存储按 `(principal, CommandId)` 判重。同参重试返回原回执和原生成身份，异参冲突。指纹递归排序 JSON 对象键，不依赖调用方序列化键顺序。服务端的新授权入口仍属后续工作。

### 单库事务与查询

[Store](../crates/dolores-infra/src/store/mod.rs) 的单个写任务拥有 SQLite 写连接，所有请求经有界队列提交。排队成功不算业务成功；只有事务实际 COMMIT 后才返回回执。调用方放弃等待不会取消已经接纳的写入，也不会提前释放该请求持有的会话写入许可。

[schema](../crates/dolores-infra/src/store/schema.sql) 同库保存项目、会话、上下文变更、同步时间线投影、输入与 run、固定 step 请求、invocation 结果、观察记录、命令回执、outbox 与工件引用。事实、必要索引、回执、CommitSeq 和 outbox 在同一事务中提交。查询使用同一个读事务返回数据和水位。

- WAL + `synchronous=FULL`；单写连接、最多四个读连接，提交队列容量 64。
- 每个会话最多一个 Active run，排队输入最多 64 项；输入消费顺序来自提交序号，不来自时钟。
- SDK `Conversation` 的 ChangeRecord 是历史来源，读取时由 SDK fold。投影只重写追加/编辑所影响的后缀，不在每次追加时重写全部时间线。
- 时间线以 SDK MessageId 为页锚，绑定 ContextVersion。上下文已编辑时拒绝继续拼接旧页。
- Outbox 分页返回独立的 `next` 与 `has_more`；快照水位不能冒充已交付游标。保留策略显式推进 floor；过期、不同 epoch 或未来游标要求重同步，存储缺口明确报错。
- schema/codec 版本不支持、历史 revision 缺口、错误 SQL 类型和不可解码内容均返回错误，不当成空历史。提交序号耗尽时回滚，不转换成浮点水位。

写入按事务信封、schema 初始化、会话变更分在 [writer](../crates/dolores-infra/src/store/writer) 中；查询、codec 和工件分别独立成模块。

### 工件

[artifacts.rs](../crates/dolores-infra/src/store/artifacts.rs) 提供内容寻址、临时文件写入、同步、发布和校验。对象只有在文件持久化后才可附加到数据库；工件租约保护尚未提交的引用。GC 先阻止新引用提交并排空已接纳提交，再读取引用集合，避免快照与引用提交之间的删除竞态。

GC 本身也进入同一受监督写队列。调用者放弃等待不会丢弃正在执行的异步文件操作或释放它持有的互斥范围；关闭超时仍保留该任务及目录所有权。

引用暂按会话保留。自动将 SDK 多模态载荷外置到工件、细粒度引用退休和保留调度还未接入；codec 不递归猜测 opaque/raw JSON 中的 base64。

Unix 发布后同步父目录；Windows 发布使用 `MoveFileExW(MOVEFILE_WRITE_THROUGH)`，依据 [Microsoft API 文档](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw)。本轮只在 Linux 验证了实现，Windows/macOS 原生运行未验证。

### 会话与恢复

[RunMachine](../crates/dolores-core/src/agent/machine.rs) 从已提交快照推导下一步。输入先持久化为 queued run，只有消费边界才加入 SDK Conversation；一个 active run 不会吞入后来排队的消息。

[SessionActor](../crates/dolores-core/src/session/actor.rs) 由目录统一创建并持有独占提交能力，对外只暴露可复制的地址。命令和控制队列分别有界；旧 run 的完成或取消不能作用于新 run。actor 不在邮箱中等待模型、工具或用户输入。目前已接入接受输入、开始、结束、取消、快照与关闭；模型完成后的自动推进尚未接入。

恢复不重新执行工具。旧 boot 的 active run 标为 Interrupted；未派发工作记为 NotExecuted；已保存派发意图但无结果的工作记为 ExternalOutcomeUnknown。完整结果和排队输入保留。发布 actor 地址前，拒绝未恢复的旧 boot 活跃工作。

会话删除使用 tombstone，停止排队/活跃运行并从列表隐藏。迟到 worker 仍可保存审计结果，不能重新写入已删除会话上下文。

### 关闭所有权

Store 和 SessionDirectory 的关闭共享调用方传入的 deadline，等待锁、队列、提交及任务退出都受它约束。超时保留任务句柄与写入权，允许后续继续监督；提交失败也不会先移除 actor。

关闭重试以真实 join 结果为依据，兼容前一次关闭已完成而重复回执随邮箱丢弃的交错。已经失败的写任务保留同一失败结果，避免再次轮询已完成 JoinHandle 或误报干净关闭。成功关闭会在返回前显式解除目录锁，即使派生进程暂留同一文件描述符也不会延迟所有权释放。

这些只是存储与 actor 的关闭边界；完整资源/模型 worker 的 RuntimeSupervisor 关闭链仍待接入。

## 验证

可复现入口：

```bash
cargo test -p dolores-core -p dolores-infra -p dolores-server --offline
cargo check -p dolores-sidecar -p dolores-tui --offline
npm run check --prefix apps/sidecar
git diff --check
```

本轮最终结果：

- 后端 300 项通过：infra 单元 237、单库/状态机集成 36、server 单元与集成 27。集成计数包含一个供崩溃测试调用的子进程辅助入口；原产品的 235 项 infra 单元回归在其中。
- Sidecar / TUI 的 `cargo check` 通过；仍有此前实现中的 warning，没有以清除 warning 替代语义重构。
- Svelte/TypeScript 检查为 0 错误、0 警告。
- 新 core、Store 和集成测试的 `rustfmt --check` 及 `git diff --check` 通过。
- 原 core 迁入 infra 的既有源码与拆分前备份逐文件比较，除模块入口外没有遗漏或内容变化，保留了工作区此前的实现。

新增验证集中于 [store 集成测试](../crates/dolores-infra/tests/store.rs) 及其按职责拆分的 [测试目录](../crates/dolores-infra/tests/store)。它们使用真实 SQLite 和 SDK Conversation；进程退出测试会启动真实子进程并在收到回执后直接 `process::exit`，不执行关闭或析构。

| 范围 | 覆盖 |
| --- | --- |
| 命令与原子性 | 并发创建重试、原身份回执、异参冲突、跨项目父会话拒绝、外键及 outbox 失败整批回滚 |
| 会话 | 排队/消费边界、单 active、旧 run 完成拒绝、停止/删除、时钟回拨不改变输入顺序 |
| 历史 | SDK fold、追加和 splice 后的身份/投影、版本化分页、codec/SQL 类型损坏显式报错 |
| 实际工作 | 固定请求重试、仅本会话可发结算能力、迟到结果一次结算、恢复不重发且区分未知/未执行 |
| 通知 | 同快照水位、连续分页、保留游标过期、epoch/未来游标、缺失记录拒绝静默跳过 |
| 关闭与崩溃 | 放弃等待仍提交、pending permit 不释放、actor 关闭失败/超时后续接管、失败任务 join、目录独占与描述符副本、提交后进程直接退出 |
| 工件 | 哈希校验、租约和已提交引用保护 GC、路径穿越拒绝、放弃等待后回收仍被监督 |

本机测试 HTTP/WS/MCP 需要允许监听回环端口；普通沙箱拒绝监听时，已用相同命令在允许本机监听的环境重跑。宿主缺少两个链接器开发别名，测试时通过 `/tmp` 中的本机动态库链接指定 `LIBRARY_PATH`；没有把宿主路径写入仓库构建配置。

本轮没有付费 provider live smoke，没有针对全部 SQLite 指令边界进行断电故障测试，没有执行 Windows/macOS 原生窗口回归或发布构建。有限模型实验、SQLite 测试和旧产品回归各自有不同证明范围。

## 接下来的实施边界

| 阶段 | 已有 | 仍需完成 |
| --- | --- | --- |
| P1 | 单库提交、索引/回执/outbox、codec、工件租约和恢复记录 | 随后续执行链路补齐持久流片段/退休、完整 SDK 工件编码与保留调度；扩展故障注入 |
| P2 | 身份、SDK Conversation 存储、RunMachine、独占 SessionActor、排队和基本恢复 | 模型/工具完成驱动、问题等待、用户编辑命令、branch reset 与上下文动作回执 |
| P3 | Step 请求与 invocation 事实存储 | ModelBinding / RequestPlan / BoundCall、partial/停止策略、动作批次、根域与资源监督接入 |
| P4 | 现有实现已从 core 移入 infra，原测试仍在 | provider、本地工具与 MCP 仅通过新模型/提交/监督链执行，删除旧 handler 和业务状态副本 |
| P5 | 原服务和界面回归 | 版本化 typed HTTP、认证、持久 outbox 分发/订阅屏障、统一 dirty 水位缓存、Rust→TS 契约 |
| P6 | 新存储拒绝隐式导入，旧数据保持独立 | 只读导入与核对报告、一次生产切换、删除原多库/兼容执行路径、跨平台产品验收 |

没有新增可在两个执行器之间切换的产品开关。下一批从会话完成消息、固定计划与已校验调用开始，继续使用临时 DataSpace 验证；生产切换仍须满足主方案第 17–18 节。
