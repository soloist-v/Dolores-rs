# Agent 通信、调度与生命周期重构方案

日期：2026-10-30。状态：生产路径已实施，Rust 与前端回归已通过；实现与验收记录见第 17 节。有界状态模拟与自动化回归不等于完整系统的形式化证明。

本文定义统一 `agent` 工具、父子协作、消息投递与任务树收尾。它更新 [Agent 执行方案](agent-runtime-redesign.md) 的一次性子任务、途中输入和父子生命周期设计；[统一工具运行时](unified-tool-runtime-design.md) 的实例身份、资源租约与关闭规则继续成立。[会话日志](conversation-storage-redesign.md) 和 [文件存储方案](context-and-conversation-files-refactor.md) 继续决定物理持久化布局。发生冲突时，这些范围以本文为准。

## 1. 目标与最小模型

Agent 是有连续上下文的协作者；Run 是一次执行；Work 是一次实际异步操作。新增的唯一生命周期概念是 **TaskScope**：由一个根 Run 拥有的有限协作范围，包含其创建的子 Agent、后续通信 Run 和必要投递责任。它回答“用户这次任务结束前，谁还必须被处理”，不能由某次工具调用或等待者代替。

`TaskScopeId` 直接使用根 `RunId`，不再发明等价的 TaskId。根 Agent 可跨多个根 Run 存活；不同根 Run 使用不同 TaskScope。同一 Agent 始终至多有一个执行中或收尾中的 Run。排队的新用户任务不会被旧任务树的消息唤醒或修改。

```text
宿主拥有 AgentRuntime
  └─ 根 Agent / 根工具域                       跨根 Run 存活
       └─ 根 Run / TaskScope                  一次用户任务
            ├─ 子 Agent A：Run → Idle → Run
            └─ 子 Agent B：Run → Idle
                 └─ 子 Agent C
```

父子关系表达监督和控制权；ToolDomain 表达共享能力对象；Run 表达执行与预算。三者不能相互充当身份或寿命。任务树关闭不等于根工具域关闭，根 Run 结束也不等于产品会话删除。

| 约束 | 契约 |
| --- | --- |
| 唯一写入者 | 每个 Agent 只有一个上下文控制器；工具只能提交命令，不能直接改对方历史 |
| 唯一监督 | 一个 Runtime 登记所有 Agent；TaskScope 持有全部派生责任，无第二套运行循环 |
| 真实身份 | AgentId、RunId、MessageId 各有用途；AgentId 到 SessionId 的映射属于宿主 |
| 来源明确 | 人类输入、正式委托、Agent 来信和运行时结果通知有不同的类型来源 |
| 消息不丢 | 已接纳输入最终为 Applied 或明确的 NotApplied；不能通过换 Run、关窗口或重试消失 |
| 完成有屏障 | 未结算工作、投递、接纳预留和未处理结果通知均阻止根任务正常完成 |
| 实例严格继承 | 子 Agent 的每个继承 ToolId 仍指向父级同一个 `Arc<Tool>`，派生不调用工具工厂 |
| 取消不越权 | 子 Agent 关闭不关闭共享根资源；普通通信不取消对方或其子树 |
| 等待不持有寿命 | `wait` 超时、来信或调用者退出只结束观察，不释放子 Agent 的监督责任 |
| 事实不靠通知 | Journal 和回执决定结果；WebSocket、Notify 和界面订阅只负责唤醒与失效通知 |

## 2. 生命周期与监督边界

### 2.1 三层状态

| 对象 | 状态 | 含义 |
| --- | --- | --- |
| Agent | Opening → Open → Closing → Closed | 执行身份的寿命；Closed 不重新打开 |
| Run | Queued → Active → Draining → Finished | 一次执行；延续既有结束意图、实际收尾和最终裁决的区分 |
| TaskScope | Open → Sealing → Closed | 任务树的准入与整体收尾；Sealing 不重新开放 |

`Idle` 是 Open Agent 没有待执行 Run、接纳预留或待处理输入的派生状态，不另存一个可漂移的开关。`AwaitingMessages`、`JoiningChildren` 是 Active 的等待阶段，不是 Finished。

子 Run 完成后，Agent 回到 Idle，保留上下文和工具视图，仍可处理后续来信。子 Agent 不再因一次 `subagent` 工具返回而自动关闭。Idle Agent 占用实例容量，显式 `close` 或 TaskScope 收尾后才释放。

子 Agent 由 TaskScope 中的父 Agent 节点拥有，**不由发起 `spawn` 的 Work、某个 Step 的取消令牌或某次 `wait` 拥有**。Run 仅拥有自己的 Work；TaskScope 监督派生 Agent 的全部 Run。更新旧方案 A06：普通 Run 的 Finished 证明自身工作已结算；根 Run 的 Finished 还必须证明整个 TaskScope 已关闭。子 Run 的结果不自动被称为“整个子树均已关闭”。

### 2.2 关闭边界

| 操作 | 停止执行 | 关闭哪些身份 | 根工具域 |
| --- | --- | --- | --- |
| 子 Run 结束 | 仅结束该次执行 | 不关闭 Agent | 保留 |
| `agent.close(child)` | 停止目标及其后代的 Run | 关闭目标子树 | 保留 |
| 用户停止根 Run | 封闭整个 TaskScope，停止并收尾 | 关闭全部子 Agent；根 Agent 可保持 Open | 保留可复用资源 |
| 根 Run 正常完成 | 先满足完成屏障 | 关闭所有 Idle 子 Agent，再结束根 Run | 保留 |
| 关闭会话 / 应用退出 | 先封闭并收尾所属任务树 | 关闭根与全部子 Agent | 根所有者最后关闭资源 |

关闭返回“已接纳关闭”与“实际已关闭”两种结果，不能混用。只有本地工作、借用租约、必要提交与节点关闭均结束才发布 Closed 并释放容量；未完成则保持 Closing 和所有权。远端副作用 Unknown 仍单独记录。

## 3. 统一 `agent` 工具

工具使用带判别字段的 enum；五个 action 共用身份、权限和回执模型。`close` 用于主动释放长期空闲的子树，无需另建 stop/kill/broadcast 工具。

| action | 主要参数 | 返回 | 副作用 |
| --- | --- | --- | --- |
| `list` | `include_closed?`、`cursor?` | 当前任务树分页快照，包含自身、父子关系和可操作性 | 只读 |
| `spawn` | `task`、`title?` | AgentId、首个 RunId、TaskScopeId、接纳回执 | 创建并启动子 Agent，立即返回 |
| `send` | `agent_id`、`message`、`run_id?`、`in_reply_to?` | 稳定消息身份及目标接纳回执 | 投递，不等待处理或回复 |
| `wait` | `agent_ids?`、`run_ids?`、`until?`、`timeout_ms?` | 完成结果、来信提示、关闭状态或超时 | 观察；可取消 |
| `close` | `agent_id` | 关闭接纳回执及状态 | 封闭并收尾有控制权的子树 |

```jsonl
{"action":"spawn","title":"检查附件迁移","task":"检查旧库迁移是否会丢失图片，给出证据"}
{"action":"list"}
{"action":"send","agent_id":"child-id","message":"重点检查父会话删除后的附件可读性"}
{"action":"wait","agent_ids":["child-id"],"timeout_ms":30000}
{"action":"wait","timeout_ms":30000}
{"action":"close","agent_id":"child-id"}
```

`spawn` 接纳成功不代表模型已经开始生成；返回之前，首个 Run 和委托输入必须已经可靠接纳，实例及容量已有监督者。工具调用超时、响应丢失或等待者取消都不生成第二个子 Agent；相同派生命令键解析到同一身份。

省略 `wait` 目标时等待本 Agent 的新输入或子级结果通知。指定目标时只允许当前 Agent 的后代，默认等待接纳时冻结的 Run，而非“这个 Agent 以后所有任务结束”。`run_ids` 可明确等待历史或当前 Run，必须属于相应子树。`until=closed` 明确观察节点关闭；默认 `until=run_finished`。多个目标采用 any 语义；超时返回各目标快照。默认等待 30 秒，单次最多 60 秒，并受既有绝对截止时间约束。

### 3.1 列表与任务信息

```json
{
  "scope_id":"root-run-id",
  "self_id":"current-agent-id",
  "revision":42,
  "agents":[{
    "id":"child-id",
    "parent_id":"parent-id",
    "title":"检查附件迁移",
    "task":{"origin":"delegation","message_id":"assignment-id","summary":"检查旧库迁移是否会丢失图片","truncated":false},
    "lifecycle":"open",
    "activity":"running",
    "current_run_id":"child-run-id",
    "can_send":true,
    "can_wait":true,
    "can_close":true
  }]
}
```

标题与正式任务是展示数据；成员身份、控制权和存活状态取 Runtime 的真实监督关系。`task` 更新自最近的真实用户任务输入或正式委托，来源保留为 `user/delegation`。Agent 来信、工具结果、结果通知不覆盖它，不能直接取最后一个 SDK user-role 消息。若产品保留“最新用户任务”这一名称，只能把 `origin=user` 解释为真人输入，不能把父级委托冒充真人。

列表的任务摘要可确定性截取并标明 `truncated`，完整任务仍可按消息身份查询；这不改变 Journal 上下文。`include_closed=false` 默认列出 Opening/Open/Closing 节点；Closed 记录按需查询。`can_*` 仅为快照提示，实际操作必须重新检查。列表不包含其他根 Run 的 Agent，也不把产品中所有历史会话作为在线目录。

### 3.2 操作权限

同一 TaskScope 的存活 Agent 默认可互发消息，包括父子和兄弟；不开放跨任务树寻址，也不因工具实例共享而扩大通信范围。禁止通过 `send` 给自身制造后续任务。`spawn` 只能派生自身的子级，受深度、容量和继承权限约束。`in_reply_to` 只关联已有消息，不改变来源、目标、调度效果或权限。

`wait/close` 只针对自身的后代；不能等待祖先的正常完成，不能关闭自己、祖先、兄弟或根。根任务/应用停止由宿主调用控制接口。等待边始终沿父子树向下，无需另建通用循环依赖管理器。

## 4. 输入、来源与消息类型

复用现有输入接纳、Journal、收件箱、采用水位和回执。运行时扩展输入 envelope，来源与调度效果分别为 enum，避免用字符串前缀猜来源或把来源等同于控制权限。

```rust,ignore
InputOrigin = User { principal_ref }
            | Delegation { parent_agent, spawn_command }
            | Agent { sender_agent, sender_run, sender_work, in_reply_to }
            | RuntimeNotice { child_agent, child_run, notice_kind };

InputEffect = Steer | Cooperate;
InputTarget = NewRun | Run(RunId) | Agent(AgentId);
```

这些是独立的语义，不是新的 SDK Message 镜像。正文继续使用 SDK 内容类型；通信工具第一版只接受非空文字，后续附件复用现有 FileId 导入边界。宿主和可信调用 capability 决定 origin、effect、scope、身份与时间；模型参数只能选择合法目标、正文和回复关联，不能伪造发送者、提升为真人或改成强制中断。

真人中途修订沿用 Steer；普通 Agent 来信和结果通知固定为 Cooperate。正式委托只由 `spawn` 建立首个任务；对既有子 Agent 的 `send` 是该协作范围内的跟进，不偷偷创建新的正式委托定义。

Agent 来信是独立的对话事实，保存完整正文与来源，消息身份不随采用 epoch 改变。在 SDK 边界将其编码为带明确发送者标识的可读输入；即使 SDK 只能使用 user role，也不能在数据库、界面或权限判断中把它当作真人输入，更不能编码成 system/developer 指令。每次请求读取 Journal 已采用上下文，不恢复图片隐藏或历史投影状态。

## 5. 投递协议与成功的含义

`MessageId` 在 DeliveryPrepared 前分配，目标直接以该身份作为 InputId，不引入等价的 DeliveryId。正文内容哈希不作为消息身份：相同文字可以合法发送多次。源 Work 与 action 内逻辑序号导出稳定 command key；重试沿用相同身份。

### 5.1 跨会话持久化

一个会话一个 SQLite，不能假装发送端、接收端和根树目录有跨库原子事务。

1. 在 TaskScope 和发送者的短控制边界检查权限，登记投递责任；冻结目标身份和正文指纹。
2. 发送端 Journal 保存 `DeliveryPrepared`。它是已准入 Work 的可靠意图，包含稳定键、目标、来源和内容引用。
3. 接收端在自身原子接纳边界预留责任、解析目标 Run；事务中记录输入、来源、消息和必要的 `RunQueued`。
4. 接收端 COMMIT 后才确认 Accepted。回执固定 InputId、目标 AgentId/RunId、scope、fingerprint 和接纳水位。
5. 发送端记录接纳/拒绝结局并返回工具结果。调用者丢失回执时，先按原键查询接收端；已有接纳结果不能重新解析目标或重新创建 Run。

接收端对尚未 COMMIT 的同键请求也复用同一受监督接纳操作，不能只查询已提交表后重复预留。明确没有任何已接纳或在途操作时，Agent 定向才可重新尝试接纳；显式 Run 定向始终绑定原 Run。

发送端未确认时为 Unresolved，不谎称失败后换键重投；只有接收端明确无接纳且拒绝原因已确认时才记录 Rejected。接受回执可在停止后查询。相同键不同内容、scope 或目标返回 CommandConflict。

| 状态 | 承诺 |
| --- | --- |
| Accepted | 目标 Journal 已持久保存完整消息及投递归属 |
| Applied(context_version, epoch) | 已进入后续模型请求的采用上下文 |
| NotApplied(reason) | 曾被接纳，随后因明确收尾/替代规则未采用，正文与原因仍保留 |

Applied 不证明模型已经理解或完成，send 不等待业务回复。目标内按接纳序号排序；不承诺跨 Agent 的全局消息顺序。不以该协议宣称任意工具副作用 exactly-once；它只提供消息接纳去重和一次采用。

### 5.2 存储归属

接收端 `inputs` 是待采用消息的唯一可靠来源，inbox 只是其内存投影。复用消息表与文件引用，增加类型化来源和实际目标关联；Agent 来信不得继续统一标成 `source_kind=user_input`。非对话投递意图、节点关系和结算回执属于执行事实/索引，不塞进消息正文。

TaskScope 的节点声明、准入、关闭及未完成控制操作记录在根会话的执行日志中；每个子会话仍拥有自身 Journal、上下文和文件。根日志不复制全部子历史。必要的投递 outbox 是日志的待结算投影，不能再建立独立可漂移的业务消息队列。

正文或结果中的文件跨会话使用显式的会话身份和受控导入；目标会话取得自己的文件目录与索引引用后才接纳，不保存永久的父目录路径。关闭 Agent 不删除其消息和文件；GC 仍包含所有 epoch、未采用输入、投递意图和结果引用。

## 6. 调度：接纳与执行分离

所有接纳预留都先于第一个 await 登记，由 Runtime 的监督任务持有。Agent 接纳门与 TaskScope 准入共享一致的逻辑边界，锁内不进行数据库 I/O、等待工具或调用其他 Agent。

| 目标状态 | 普通 `send(agent_id)` |
| --- | --- |
| Active，包括等待消息/子任务 | 投递同一个 Run，不重置预算、不取消当前工作 |
| 已有 Queued 通信 Run | 合并到该 Run 的有序 inbox，不再创建一个 Run |
| Open 且 Idle 的子 Agent | 原子预留一个后续 Run；输入和 RunQueued 同事务接纳，交给原控制器执行 |
| 根 Agent 的根 Run 正在收尾 | 明确拒绝，不自动变成下一次根任务 |
| Draining / Closing / Closed | 明确拒绝，不换投、不复活 |
| 显式 run_id 已结束或不匹配 | RunClosing/TargetMismatch，不使用“当前 Run”替代 |

Idle 唤醒沿用派生准入协议：TaskScope 根日志先有稳定 RunId 的准入预留；目标事务确认 RunQueued/输入后记录树绑定，绑定确认后控制器才能执行。内存中的预留必须原子转移为该 Run 的监督责任，不能先释放消息投递/通知责任再登记新 Run。跨库中断时按预留与目标回执重建；根日志绑定未确认时保留责任，不提前启动模型 I/O。spawn 同样使用这一协议，不另造一种派生调度。

两个消息同时命中 Idle Agent，只能预留一个唤醒 Run；实际分配结果进入回执。若前一 Run 与新消息竞争正常完成，预留先赢则本 Run 继续处理，结束先赢则按 Agent 定向语义启动后续 Run；显式 Run 定向只能拒绝。无论哪条路径，去重都先解析原回执。

Cooperate 不修改已经发送的模型请求，也不取消模型、工具或子 Agent。当前模型回合及其必要工具反馈完成后，在下一次请求之前采用 inbox 的一个连续前缀。请求快照冻结 context_version 和输入水位；不能把新来信插进尚未配对的工具调用/结果之间。

准入检查必须区分“有待采用消息”和“存在使旧 Step 失效的修订”。当前代码中以 `gate.intake > 0`、`!inbox.is_empty()` 拦截旧 Work/子 Run 的统一判断必须调整：只有未结算或新接纳的 Steer 才建立重规划栅栏，Cooperate 不阻止当前冻结批次的合法准入。请求保留全部输入的采用水位；Steer 栅栏从类型化接纳事实及其序号派生，不建立另一份历史或独立消息代次。wait 的来信唤醒也不得使用会取消子任务的 `step_cancel`。

如果模型已经提出完成而有待采用输入，先采用再决策。普通来信不能借机重置当前 Run 的 steps 或根任务的累计预算。Idle 子 Agent 的后续 Run 虽有新 RunId，仍属于原 TaskScope，累计资源限制不清零。

没有有效根 TaskScope 的来信不启动根任务；新的根任务只能由宿主的正式用户任务/显式调度入口创建。

## 7. 可被来信唤醒的等待

仅提供异步 send 仍不够：父 Agent 阻塞等待子任务，而子 Agent 等父亲回答时，必须给父控制器重新获得模型决策权的机会。

`wait` 的任何一个条件都可以结束观察：目标 Run 已完成、目标达到明确的关闭条件、本 Agent 有尚未采用的新输入、等待截止时间、调用方停止。登记等待者和读取输入水位之间必须消除 lost wakeup；进入 wait 前已有待采用输入时立即返回 `input_available`。

- 来信使 wait 作为**成功的观察结果**返回 `input_available`，随后结算该工具调用并由控制器采用消息；不取消子任务，也不由 wait 偷读/消费 inbox。
- `timeout` 不表示子任务失败；返回各冻结目标的状态。`until=closed` 也不能把 Finished Run 当成 Closed Agent。
- `run_finished` 返回持久化 outcome 和完整可公开答复，包括 typed image/文件，而非只返回截断 final_answer 字符串。结果引用包含来源 Agent/Run 和答复消息身份；读取文件时导入调用者会话自己的 FileStore，不转交永久的子级 file:// 路径。同一 TaskScope 内已经结束的历史 Run 同样可重复读取；跨旧 TaskScope 的历史查看走宿主会话查询，不开放旧树通信。
- 同时有来信和结果时可一起返回状态；正文输入只由统一采用路径加入一次，不再复制成 wait 的第二份用户消息。
- wait 是编排屏障，只观察事实，不占普通工具执行池、子级实例名额或共享资源的独占租约，不能阻塞实际执行者。

任意长工具或不可取消操作仍可能延迟安全采用；不能承诺“来信即刻打断任何执行”。需要停止/纠正时由真人 Steer 或有权者 close 表达，不能让 send 的文字暗中变成控制命令。

### 7.1 子 Run 的完成通知

每个子 Run 结算后自动产生一个发往直属父 Agent 的可靠结果通知，身份由 `(scope, child_agent, child_run, notice_kind)` 确定。通知只携带结局和结果引用；完整答复通过 `wait` 读取。它不是对每条消息的自动回信，不触发无限确认循环，也不要求模型主动调用 send 才能被父级发现。

结算通知复用目标输入采用路径，但使用受监督的控制事实准入，不与普通 send 争抢最后一个用户消息槽位。其总量受 TaskScope 接纳 Run 数及预算约束；不得演变成无界队列。每个派生 Run 从准入起就有一份待结算通知责任，不能在工作计数减为零后才临时增加，否则完成屏障会出现空窗。

通知在目标日志接纳前始终由监督者保有责任；重试不创建新通知。父级已关闭时记录明确的 NotApplied/无法投递结局并保留子结果。通知的来源是 RuntimeNotice，不是假用户任务；它不会自动代替父模型读取、验证和整合子成果。

## 8. 正常完成与任务树收尾

模型结束一轮、模型提供有效答复、Run 可完成、Agent 可关闭是不同判定。保留现有模型协议与答复有效性检查；本方案增加整棵任务树的完成边界。

模型提出最终答复时，当前 Agent 无待采用输入且自身 Work 已结算，可形成完成候选。普通子 Run 可以结束并发布结果，派生工作仍由 TaskScope 持有，不能因该结果出现而脱离监督。根 Run 还必须检查整个 TaskScope：

```text
可封闭正常完成 = 有有效根答复候选
              ∧ 没有接纳/创建/投递预留
              ∧ 没有未结算 Work、Queued/Active/Draining 派生 Run
              ∧ 每个已准入派生 Run 的结果通知已有确定结局
              ∧ 存活节点没有待采用输入
              ∧ 没有未决命令提交或必要发布责任
```

Idle 子 Agent 本身不阻止形成封闭条件；未完成的创建和关闭操作会阻止。若仅剩派生工作或通知，根控制器进入 `JoiningChildren` 并休眠，不能重复调用模型空转，也不能无限阻塞在无法响应来信的 join 中。通知或其他输入到达后在安全边界采用，再让模型决定继续整合还是完成。

根正常封闭与 send/spawn/Idle 唤醒使用同一准入门：先赢的接纳预留使封闭失败；先赢的 Sealing 使新操作明确拒绝。根模型完成候选被新采用输入作废，必须重新决策，不能采用输入后仍发布旧候选。候选答复作为真实模型观察继续保留；撤销完成资格不能删除已经出现的回复。

封闭后拒绝新成员和新输入，关闭全部 Idle 子 Agent；实际关闭和已有控制责任均结算后，记录 TaskScopeClosed、根 RunFinished，发布最终时间线裁决。此时根 Agent 可以为下一根 Run 服务。旧 TaskScope 的任何迟到消息都不能进入新任务。

## 9. 人类修订、停止和 new_context

| 事件 | 调度效果 |
| --- | --- |
| Agent 普通来信 | Cooperate；不使现有工具/子树失效 |
| 真人 Steer 当前 Agent | 冻结旧 Step 准入、结算旧工作，停止并关闭其旧派生子树，在安全边界采用修订，保留当前 RunId |
| 真人停止根 Run | 立即选择终止意图并封闭整个 TaskScope；结算工作、投递和输入，关闭子 Agent |
| `agent.close` | 仅封闭目标子树；已接纳消息必须 Applied 或 NotApplied，不影响其他分支 |
| `new_context` | 仅改变调用者的上下文 epoch，不改变 AgentId、TaskScope、预算或工具对象 |

Steer 关闭旧派生子树，是显式重规划策略，防止旧任务的 Idle Agent 被其他消息重新唤醒。它不自动把真人修订广播成每个子级的新任务。当前 Agent 的后续 spawn 使用新的正式上下文；新 Agent 使用新身份，旧节点仅供历史查询。

停止之后禁止新的准入，但已经取得责任的投递必须查询或结算。目标 COMMIT 先发生的消息仍然为 Accepted，必要时再记录 NotApplied；不能撤销历史来伪造“从未收到”。发送者取消也不能抹掉已经投递的事实。真正无法确认的提交保留 Unresolved 与监督责任，不能靠等待超时声明 Closed。

new_context 与消息采用共用上下文写入者：工具结果和显式 epoch 切换先可靠记录，再将尚未采用输入按顺序加入新 epoch。已在旧 epoch 采用的输入不会自动重新注入。停止时不再启动后续消息驱动的 Run；所有未采用输入逐条记录终局原因。

## 10. 核心与宿主接口

```text
agent 工具（一个共享实例，按调用者解析身份）
        ↓ AgentControl 抽象
AgentRuntime / TaskScope / 唯一 Agent 控制器
        ↓ 注入端口
Journal、ChildFactory、模型、工具视图与宿主展示数据
```

`AgentControl` 只提供 list/spawn/send/wait/close。调用上下文携带 Runtime 签发的 capability、TaskScopeId、实际 AgentId/RunId/WorkId；模型不能构造这些权限。工具对象不能捕获某个父 Agent、父 Run 或可变上下文。父子调用严格使用同一个 `Arc<Tool>`，仍然得到各自的调用者身份。

Runtime 独占成员关系、准入、唤醒选择、关闭和单控制器调度。ChildFactory 负责生成子级定义及宿主 Session/Journal，不执行第二套 spawn/等待循环；它取得已经派生的工具视图，只能缩小权限，不能重新创建继承工具。模型和生成配置取实际父调用者的冻结配置，不固定绑定最初的根配置。

宿主负责 AgentId/SessionId 映射、标题/摘要、SQLite、文件、HTTP、鉴权与 UI。AgentManager 若保留，只能是产品索引或 Runtime facade，不能另有 inbox、执行状态机或关闭监督。

当前 `ExecutionAgent::new` 为每个对象创建独立 kernel 的方式需要调整：由宿主装配一个可管理多个根的 Runtime，统一登记父子实例，再用 TaskScope 隔离通信。不能只依赖产品 HashMap 查到句柄，就宣称内核拥有完整父子关系。

回调和通知不拥有执行权限。持有宿主展示数据不意味着核心 Agent 查询数据库；核心也不导入 Tauri、Axum、SessionData、安装器或全局事件总线。

## 11. 崩溃恢复与跨库顺序

| 中断位置 | 恢复行为 |
| --- | --- |
| 派生意图已记录，子库尚未发布 | 按原 AgentId 解析创建状态；在原监督责任下完成或撤销，不重复创建 |
| 子 Run 已接纳，spawn 回执丢失 | 按原命令返回同一 Agent/Run；不能重新执行任务 |
| DeliveryPrepared 后，目标无回执 | 查询目标确定未接纳后，才按任务树状态重投或拒绝 |
| 目标 Accepted 后，发送端未记录 | 解析原目标回执，补记已接纳，不产生第二条消息 |
| Accepted 后，采用前 | 从目标 inputs 恢复，继续采用或明确 NotApplied |
| 子 Run 已 Finished，通知尚未接纳 | 从已登记的通知责任恢复，解析/重投同一通知 |
| 父级已封闭，子级尚未关闭 | 保持 Sealing/Closing、所有权和索引，继续真实收尾 |

进程重启后默认沿用既有 ProcessLost 策略：恢复日志与控制责任，收尾原任务树，不自动重放模型、浏览器或其他工具副作用。对确定的接纳回执做去重查询是控制恢复，不是恢复模型执行。

若宿主以后显式提供“恢复未完成任务”，必须先重建完整监督树、租约和已接纳输入，才能开放准入。相同逻辑身份不证明跨进程工具实例相同；新根工具域要记录为新运行实例。Closed 子 Agent 不因为旧消息到达而恢复。

根会话的运行所有权必须覆盖其 TaskScope 收尾；每个子会话也有独占控制器租约。关闭一个数据库连接、HTTP 超时或手机离线都不释放执行所有权。不能持有发送端数据库事务去等待接收端事务；所有跨库步骤均是独立提交和可解析回执。

## 12. 容量、错误与无死锁边界

复用现有工具、深度、输入和 Run 上限，并增加 TaskScope 的累计使用统计。限制应同时约束存活 Agent、并发 Run、普通待采用消息、正文大小、累计模型/工具/消息工作及截止时间。新 Run、来信、超时重等都不能清零父任务累计预算。

spawn 容量不足立即返回 Backpressure，不占住父控制器等待可用名额；名额从创建预留到 Agent 实际 Closed 全程有效。Idle 也占实例名额。普通 send 超限明确拒绝，不截断正文；列表分页和任务摘要上限不影响完整消息存储。

| 结果 | 工具和调用方应如何理解 |
| --- | --- |
| TargetNotFound / ScopeMismatch | 无可寻址目标，不能按相同 ID 搜索其他会话补投 |
| AgentClosing / RunClosing | 准入已封闭；保留原消息及目标，不自动换 Run |
| Forbidden / InvalidWaitTarget | 权限或等待方向不合法；正文不能改变这个判断 |
| Backpressure | 没有接纳；释放临时预留，允许同键重试 |
| Unresolved | 提交结果尚不确定；查回执，禁止换键重复发送 |
| wait timeout / input_available | 正常观察结果，目标任务继续受监督 |
| NotApplied | 已接纳输入有明确未采用终局，不等于消息不存在 |

所有等待通知先注册再检查状态，消除 lost wakeup。普通 send 不等待回复；wait 不占执行资源且可由来信唤醒；wait 目标只沿祖先到后代方向。这些规则消除了运行时强加的父子互等。它们不保证任意模型都会正确回答问题，也不能保证不结束的外部操作最终结束。

## 13. 产品与多端接入

新增任务树快照、消息回执查询和节点/Run 状态查询。界面展示真实的发送者、目标、任务来源，以及已接纳/待采用/已采用/未采用状态；子会话完成一轮后显示 Idle，而非误标 Agent 已关闭。

浏览器和手机仍通过服务端操作，不直接写 Agent inbox。真人输入来源由服务端鉴权产生，不能通过 HTTP 参数伪造为任意 Agent。WebSocket 广播仅携带 scope/agent/input 身份和失效水位；客户端先订阅再获取快照，收到通知再查询接口。离线、断线与关闭详情页不停止任务。

父会话可打开子历史与查看结果，数据来自各自会话数据库。归档/导入保留消息来源、投递回执和原 scope 身份作为历史；导入会话不自动启动历史 Agent，也不把历史 scope 注册成在线通信范围。

## 14. 典型流程与关键反例

### 14.1 子 Agent 向等待中的父 Agent 提问

```text
父：spawn(A) → 得到 AgentId/RunId → wait(A)
子：send(父, "需要覆盖 Linux 还是 Windows？") → 得到 Accepted
父：wait 返回 input_available → 结算工具 → 采用来信 → 模型决策
父：send(A, "两者都检查") → wait(A)
子：采用回复 → 完成 Run → 监督者发送结果通知
父：wait 读取完整结果 → 验证整合 → 满足屏障后关闭任务树
```

子 Agent 等待父回复时调用无目标 wait，不能等待父根 Run 完成。若 wait 是不可唤醒的同步 join，这个流程会死锁；若 send 复用 steer，来信会取消子任务。两种实现均不满足本方案。

### 14.2 父级早于子级给出最终答复

父级形成候选后进入 JoiningChildren，不循环请求模型。子级的结果通知保持完成屏障，唤醒父级采用新信息；旧候选作废。父级读取结果或明确判断无需读取后重新决策，才可完成。

### 14.3 完成与来信竞争

接纳先预留：根封闭失败，投递归属固定，等待消息明确采用或未采用。封闭先发生：send 明确拒绝。没有“返回 Accepted，但 Finished 已越过消息且没有终局记录”的第三条路径。

Idle 唤醒竞争遵循相同规则：第一次预留分配后续 Run，其他并发输入加入同一个已预留 Run。重试查询原回执，不依据此刻活跃状态重新寻址。

### 14.4 关闭、后续任务和新上下文

旧子树 Closing 时父级停止等待，并不表示子树已 Closed；容量和监督保持到实际退出。根下一 Run 使用新 TaskScope，旧树来信不进入新任务。new_context 只切 epoch，不能被用来清空 pending 输入、规避未确认工作或延长预算。

## 15. 可验证性质与验收

完成安全性依赖同一准入门、预留责任、Journal 回执和最终收尾：封闭前的接纳被屏障覆盖；封闭后的接纳被拒绝。消息一次采用依赖目标的唯一消息键及 Accepted→Applied/NotApplied 的单向转换，而非 Notify 的次数。

Idle 唤醒唯一性依赖目标控制边界在第一次 await 前登记唯一 Run。无运行时等待环依赖 wait 的树方向约束；消息唤醒和无资源占用使父级可以处理子级提问。活性仍以存储可用、调度公平、工作可结束及模型采取合理动作作为前提。

附带 [有界模拟](experiments/agent-communication/model.py) 枚举投递、采用、通知、完成封闭、停止和实例关闭的交错，并检查双发送 Idle 唤醒与等待唤醒。它不模拟 SQLite/fsync、真实 SDK、远端副作用或完整预算；通过不等于实现证明。运行与结果见同目录 README 和 results.json。

实施验收至少覆盖：

1. 父子调用统一工具；list 标题/任务/来源正确，兄弟可通信，跨 scope、伪造来源和越权关闭被拒绝。
2. spawn 立即返回且重复命令只有一个子 Agent；AgentTool 和继承工具逐个验证 `Arc::ptr_eq`，孙级同样成立。
3. 两个消息竞争 Idle 唤醒只有一个 Run；消息与完成竞争不存在丢失窗口；显式旧 Run 不被替换。
4. Active 普通来信不取消模型、工具或子级；严格在协议安全边界采用；文字与图片历史不因通信被投影或隐藏。
5. wait 能因已到达/新到达的消息返回，父子提问流程可完成；超时不取消子任务，祖先等待和资源池占用被阻止。
6. 子 Run 完成通知唯一，完整结果按 wait 可读取，通知不自动制造循环回信；父级不因旧答复候选提前结束。
7. Idle Agent 不阻止正常封闭，忙碌子级、待采用消息、未确认投递和创建/关闭责任会阻止；闭合后拒绝新任务树操作。
8. 真人 Steer 结算并关闭旧派生分支；root stop、child close、应用退出覆盖全部监督责任，子级不关闭根资源。
9. 在各跨库提交点、文件发布和回执返回点注入故障；重启后接纳身份不变，未采用原因明确，外部操作不被重放。
10. new_context、会话移动/导入导出、父子文件独立、历史协议回放和多端重连继续通过既有测试。

## 16. 实施阶段与删除条件

| 阶段 | 工作 | 通过条件 |
| --- | --- | --- |
| P1 内核契约 | TaskScope、Agent 生命周期、类型化输入来源/效果、统一准入和可唤醒等待 | 内存 Journal 的状态交错、停止和无死锁场景通过 |
| P2 可靠宿主 | 子级创建端口、目录快照、跨库投递回执与结果通知、恢复与文件归属 | 故障注入通过；接纳不依赖通知或调用者在线 |
| P3 工具切换 | 统一 agent enum 工具与当前调用者 capability；移除一次性 subagent 路径 | 同实例继承、异步 spawn、双向通信、wait、close 完整可用 |
| P4 产品接入 | 存储版本迁移、消息来源、任务树/回执查询、UI 和轻量广播 | 桌面/Web 多端状态一致，旧历史可读 |
| P5 验收 | 真实适配器、并发/崩溃/退出/归档测试与文档映射 | 第 15 节逐项有证据，再标记已实施 |

不同时维护新旧两套在线通信或调度实现。当前一次性 `SubAgentToolRuntime::run_once`、各 ExecutionAgent 独立创建 kernel、等待者负责子级停止的路径和“子 Agent 禁止再次委托”的硬编码提示词均须替换。深度及派生权限由实际策略限制，不能只靠提示词。

旧日志中的 `subagent` 调用、原回执和最终结果保持历史事实；不能将旧一体化调用简单 alias 成语义不同的 spawn。旧版本已经完成的子会话迁移为历史关闭节点，不改成在线 Idle。数据库升级在排他维护窗口进行，不能对仍运行的旧树在线替换所有权。

本方案不新增第二套上下文缓存、通用消息代理、订阅主题语言、分布式锁服务或自动摘要策略。以后若支持跨宿主 Agent，传输可替换接纳端口，但 TaskScope 的真实所有权和跨进程 fencing 必须另有明确协议，不能仅靠相同 ID 宣称已支持。


## 17. 实施落点与验收记录（2026-10-30）

生产路径已替换一次性 `subagent`，仅保留其历史记录的读取与展示。普通协作只使用 `agent` 的 list/spawn/send/wait/close，不维护旧工具的可写别名。

| 边界 | 实现 |
| --- | --- |
| Runtime 与任务树 | `dolores-core/src/agent/runtime.rs` 与 `cooperation/{mod,actions,delivery,lifecycle,types}.rs`；宿主共享一个 Runtime，每个根 Run 独立 TaskScope |
| 准入与上下文 | `control.rs`、`controller.rs`；Steer 独立设置准入栅栏和取消令牌，Cooperate 只在安全边界采用；根完成候选在 JoiningChildren 休眠，未结算关闭保留输入准入，输入采用后必须重新决策 |
| 工具与宿主装配 | `dolores-infra/src/tools/agent/{mod,factory}.rs`；共享同一批工具 Arc，从当前 FrozenStep 提取模型与生成配置；ChildFactory 仅装配宿主端口，内核打开 Actor |
| 持续协作 | 子 Agent 的 Idle 后续 Run 沿用原 TaskScope，累计预算不重置；send 支持父子与兄弟，wait/close 只控制后代；无目标 wait 观察自己的 inbox |
| 唯一收尾 | Run 预留先于异步操作；输入初始准入失败也记录 RunQueued、RunAbandoned 和终局。根关闭必须等待全部绑定、投递、输入和子级实际关闭 |
| 结果通知 | 每个已接纳协作子 Run 保留通知责任，完成后用稳定消息身份向直属父级投递轻量 RuntimeNotice；根日志的 RunNoticeSettled 提交后才释放该责任 |
| 对话与控制存储 | 会话 schema v4；`input_sources` 区分来源和效果，`agent_control_records` 索引任务树与投递事实；控制正文使用 FileStore，纳入 GC、ZIP 导入导出 |
| 恢复 | `journal_cooperation.rs`；检查 Prepared/Accepted/Bound/Notice 的持久化结果，结算原回执并关闭失去进程的任务树；不重新执行模型或工具副作用 |
| 产品查询 | HTTP operation `agent_directory`（sessionId、scopeId?）、`agent_delivery`（sessionId、messageId）与既有 `resolve_input`；查询历史不会打开 Actor |
| Sidecar | 会话中的 Agents 折叠面板展示标题、正式任务摘要、身份和状态，可查看子级历史；协作消息使用独立来源标识；WebSocket 只广播失效通知，前端主动查询 |

默认范围限制为 8 个存活后代（含 Idle）、3 层派生深度、256 个累计 Run、8192 个累计 Work、4096 条普通协作消息；单条 send 至多 65536 字节，每个 Run 普通待采用输入上限为 64。`CooperationBindings.max_duration` 可设置整个范围的截止时长；默认不施加额外时限。容量在实际关闭后释放，累计额度只在新根任务中重新分配。工具视图自身不再维护另一套派生计数器。

子 Agent 使用调用时冻结的模型，已移除无效的独立 Subagent 默认模型设置。内部上下文恢复通过明确的 `start_helper` 端口运行，仍是受监督的 Work 辅助任务，同样登记到当前 TaskScope，借用父工具域并受统一容量和深度限制；其实际关闭不依赖某个结果等待者一直在线。

恢复时若通知接收方已经接纳，记录并返回原 InputReceipt；若原范围已因 ProcessLost 封闭而未接纳，则将通知责任明确结算为 `scope_process_lost_before_notice_acceptance`，不会给下一根任务补发消息。不存在“任务树已关闭但通知责任悬空”的成功状态。

已通过 `cargo test -p dolores-core -p dolores-infra -p dolores-server --offline --release`：360 项通过，2 项按原设置忽略（45 项 core、279 项 infra、31 项 server、5 项集成测试）。Svelte/TypeScript 检查无错误和警告，前端单元测试 115 项通过，浏览器交互测试 37 项通过。Linux 与 Windows release 编译检查通过。有界模型重新运行仍得到 727 个含停止状态、200 个正常完成状态，并保留阻塞等待的死锁反例。

自动化覆盖包括内存端口交错、源端和目标端提交确认同时丢失、真实 SQLite 与 FileStore、Responses HTTP/SSE 父子问答、任务树 UI 失效刷新，以及 Linux/Windows 编译。平台编译不代表 Windows 原生窗口或手机实机验收；小状态模型不证明任意模型策略、不可结束外部操作或永久存储故障下的活性。
