# 会话对话日志与存储重构方案

日期：2026-10-29。状态：已实施；代码映射、验证结果与平台边界见第 18 节。

2026-10-30 更新：[上下文与会话文件存储重构方案](context-and-conversation-files-refactor.md) 将资源 BLOB 改为同库文件索引与磁盘文件，并移除图片隐藏/恢复投影。该方案已实施；资源物理存储、codec 和归档格式以新方案及其第 8 节为准，本文保留此前实现基线。

本文是对话存储的最新目标方案：**一个会话一个 SQLite，消息按时序追加，用 epoch 区分上下文，工具图标等非对话信息独立存储。** 一行保存一条完整消息，消息内部的有序内容块保存在版本化 JSON 中，不建立 `message_parts` 主体表。

本文覆盖 [目标架构](dolores-target-architecture.md) 中 DataSpace 单库、通用 ContextBranch 存储图及相关产品迁移决策，也覆盖 [旧图标目录方案](tool-origin-icon-catalog-plan.md) 中按来源覆盖历史图标的设计。[Agent 执行方案](agent-runtime-redesign.md) 的内核边界、停止、监督、途中输入和父子工具实例继承继续成立；[交错推理](interleaved-reasoning.md) 的原生内容保留与执行校验继续成立。旧实施记录仅用于解释历史决策；本方案的正式实现使用下述每会话存储。

2026-10-30 后续设计：[Agent 通信、调度与生命周期重构方案](agent-communication-and-lifecycle-redesign.md) 定义统一 `agent` 工具、TaskScope、协作消息与 Steer 的区别、可唤醒等待及父子持续协作。该方案设计完成、尚待实施；相关生命周期和投递边界以新方案为准，本文现有实施记录不表示新方案已经落地。

## 1. 目标与明确选择

对话日志回答：谁在什么上下文中，实际发送、收到或观察到了什么。工具描述、执行状态、模型请求参数和通知进度各有自己的记录，不能继续堆入消息的 `ext_data`。

| 问题 | 选择 |
| --- | --- |
| 事务与文件边界 | 每个 Session 独立的 `conversation.db`，包括子 Agent 和 recovery Session |
| 对话主体 | 一行一条完整消息，按会话内单调 `seq` 排序 |
| 复合消息 | 一个 JSON 内保留正文、推理、调用、反馈、媒体和原生块的完整顺序 |
| 上下文阶段 | 会话内递增的整数 `epoch`，由明确的上下文切换创建 |
| 上下文采用 | 执行事实记录消息引用与 revision，不以“已写入日志”代替“已被采用” |
| 图标和工具描述 | 会话内不可变工具快照、独立图标表、内容寻址资源 |
| 工作结局 | 独立的 Work 观察，区别于模型当时收到的反馈 |
| 全局数据库 | 配置、项目管理、会话路由及可恢复的跨会话索引 |
| 物理历史编辑 | 追加编辑事实和新 epoch，保留原消息 |
| 读性能 | 为完整消息建立可重建索引，不拆散对话事实以迎合某个界面 |

不以“只有一张表”衡量简洁。简洁来自一种事实只有一个权威来源，消息、epoch、工具快照、资源和工作结局的关系可以直接解释。

完整性的边界是程序实际获得的信息。模型未提供的内部推理、无法确认的远端副作用、旧数据库已经丢失的内容不能通过推测补齐。

## 2. 不变量

| 编号 | 必须成立的性质 |
| --- | --- |
| D01 | 一个会话的对话事实、执行事实、必要索引、回执和 outbox 在同一 SQLite 事务边界内 |
| D02 | 已提交消息的身份、seq、epoch、来源和内容不可变；普通业务没有 UPDATE/DELETE 消息接口 |
| D03 | seq 是本库的追加顺序，时间、RunId、epoch、provider ID 都不代替 seq |
| D04 | 相同文本不合并消息身份；幂等重试不产生第二条消息 |
| D05 | 每条消息归属明确的 epoch；迟到内容不能默认归入当前最大 epoch |
| D06 | Run 与 epoch 独立，一个 Run 可以跨 epoch，一个 epoch 可以承载多个 Run |
| D07 | 输入接收、上下文采用和模型请求派发分别记录，不能互相推定 |
| D08 | `new_context` 不删除旧消息、不改旧 epoch、不复制旧历史正文 |
| D09 | 工具调用和反馈属于对话内容；图标、展示名、定义与运行状态不写入消息附加字典 |
| D10 | 历史工具展示只依赖冻结快照；当前工具目录更新、停用或删除不改变历史展示 |
| D11 | 调用出现身份、WorkId 和 provider wire ID 各自独立 |
| D12 | 未完成或无效响应可以记录，但不能因已保存而获得执行资格 |
| D13 | 工作实际结局不覆盖模型已经收到的结果；Unknown 不通过恢复或超时变成成功 |
| D14 | 原生块顺序、签名、加密载荷及必要协议语义可以按 codec 规则恢复 |
| D15 | 所有持久资源引用均可解析，引用保留期间不能回收相应内容 |
| D16 | COMMIT 确认后才返回成功和发布失效提示；连接断开不撤销已接纳的提交 |
| D17 | 恢复不重新执行模型或工具，不依赖 UI、通知订阅者或全局索引在线 |
| D18 | 原始日志、历史展示和模型上下文是不同查询，不能用其中一种冒充另一种 |
| D19 | 导出的会话包含其历史展示和回放所需的本地资源，不依赖当前安装的工具 |
| D20 | 不支持的格式、损坏的消息或引用缺口明确报错，不以空历史或默认角色替代 |

这些性质是设计和验收标准。SQL 约束、类型约束和有限状态实验分别覆盖其中一部分，不把一份文档或一次有界验证称作整个程序的形式化证明。

## 3. 数据归属与目录

```text
data/
  data.db                         # 项目、配置、会话位置、跨会话读索引
  sessions/<session-id>/
    conversation.db               # 此会话的权威记录与持久资源
    conversation.runtime.lock     # 宿主写入所有权
    private/                      # 工具私有工作文件
    processes/                    # 运行中的过程文件
    subsessions/<child-id>/
      conversation.db             # 子会话独立记录
```

“一个 SQLite”指一个逻辑数据库；SQLite 运行时产生的 WAL/SHM 是该数据库的组成，不是第二份事实来源。在线备份必须使用受控快照机制，不能只复制正在写入的主文件。

每个库在头部保存唯一 `session_id` 和 `store_generation`。消息无需在每行重复 `session_id`。API、跨库引用和导入导出使用带 Session 身份的消息引用，不能把不同库里的 `seq=1` 当成同一条记录。

全局库对项目归属、配置等产品信息拥有权威；会话库对消息和运行事实拥有权威。全局的最后消息、运行摘要、搜索结果等是带来源水位的投影。两库不双写同一份可变权威，也不承诺跨库原子提交。

父子会话各自提交。父会话记录的子任务调用及返回摘要是父会话中实际发生的交流，子会话的内部思考和调用只保存在子库。跨库来源引用必须带子 Session 身份；父会话需要保留的返回内容在父库中物化，不依赖子库永远存在。工具实例共享仍由根运行时及 Scope 保证，数据库快照不恢复原来的 `Arc<Tool>`。

## 4. 身份与顺序

| 值 | 含义 |
| --- | --- |
| SessionId | 长期产品会话，也是数据库的逻辑归属 |
| MessageId | 一条交流事实的稳定身份 |
| MessageSeq | 本库的消息追加位置，用于日志查询和分页 |
| Epoch | 本库上下文阶段，从 0 开始递增 |
| ContextRevision | 本会话上下文采用状态的单调版本 |
| RunId | 一次任务的执行归属 |
| WorkId | 一份实际工作，沿用 Agent 内核身份，不新增等价 AttemptId |
| CallRef | 一次调用出现位置：`(MessageId, content_index)` |
| CommitSeq | 本库事务顺序，与消息 seq 分开 |
| StoreGeneration | 恢复旧备份、克隆或不连续重建后的游标隔离身份 |

seq 和 CommitSeq 由受监督提交器在事务内分配，已确认的位置不复用；回滚且未对外可见的分配不属于历史。MessageId 在准备提交时确定，命令重试复用同一个身份。

一个事务可以追加多条消息，也可以只记录停止或执行结局。因此 CommitSeq 与 MessageSeq 不相等。epoch 分组也不要求在 seq 上形成完全连续的区间：旧 Work 的迟到观察仍可能归旧 epoch。

CallRef 不使用工具名称，也不使用上游的 `tool_call_id` 作为全局身份。同一个 wire ID 可以出现在不同请求中；同一响应中的重复 wire ID 可以作为无效观察保存，但校验后不得执行。

## 5. 对话主体与 codec

### 5.1 一行一条消息

`messages` 保存角色、来源、归属和完整消息。`content_json` 使用明确版本的存储 codec，保留 SDK 原生语义；本方案不另造逐字段同步的最低公分母 Message 模型。

```text
消息 m1，assistant
  [0] Reasoning
  [1] Text
  [2] ToolCall
  [3] Reasoning
  [4] ToolCall
```

上述是一个消息行内的有序内容，不是五条消息。用户文字加图片同样是一条消息。工具结果通常是另一条消息；不能把后来发生的结果追加到已提交的助手消息里。

`role` 是经 codec 校验的查询字段，与内容一致；不再保存只能表达首块的 `user_content_type` / `assistant_content_type`。需要块级检索时使用派生索引，正文仍由完整消息拥有。

消息来源必须可解释，区分真实用户输入、模型输出、工具反馈、运行时注入和历史导入。来源 ID 指向相应输入、Work 或明确的上下文操作。来源关系由受控提交验证，不使用任意 UI metadata 充当来源。

`run_id` 可以用于自然分组，但运行状态、是否最终回答、token usage 和耗时属于运行或请求记录。没有 Run 的管理性消息不编造 RunId；无法恢复来源的旧数据明确标记为导入来源。

### 5.2 核心表 DDL

下列 SQL 定义对话主体的最小结构；执行、资源和查询索引的逻辑结构见后文。所有写入口仍须验证 codec、来源关系和状态转换，不能仅凭 DDL 宣称所有语义均已满足。

```sql
CREATE TABLE session_meta (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    session_id TEXT NOT NULL CHECK (length(session_id) > 0),
    store_generation TEXT NOT NULL CHECK (length(store_generation) > 0),
    schema_version INTEGER NOT NULL CHECK (schema_version > 0),
    current_epoch INTEGER NOT NULL REFERENCES context_epochs(epoch)
        CHECK (current_epoch >= 0),
    context_revision INTEGER NOT NULL CHECK (context_revision >= 0),
    last_message_seq INTEGER NOT NULL CHECK (last_message_seq >= 0),
    last_commit_seq INTEGER NOT NULL CHECK (last_commit_seq >= 0)
);

CREATE TABLE commits (
    commit_seq INTEGER PRIMARY KEY CHECK (commit_seq > 0),
    command_key TEXT NOT NULL UNIQUE CHECK (length(command_key) > 0),
    fingerprint TEXT NOT NULL,
    facts_version INTEGER NOT NULL CHECK (facts_version > 0),
    facts_json TEXT NOT NULL CHECK (json_valid(facts_json)),
    committed_at TEXT NOT NULL
);

CREATE TABLE context_epochs (
    epoch INTEGER PRIMARY KEY CHECK (epoch >= 0),
    reason TEXT NOT NULL CHECK (
        reason IN ('initial', 'handoff', 'recovery', 'history_edit', 'import')
    ),
    source_epoch INTEGER REFERENCES context_epochs(epoch),
    source_revision INTEGER CHECK (source_revision >= 0),
    opened_commit_seq INTEGER NOT NULL REFERENCES commits(commit_seq),
    seed_json TEXT NOT NULL CHECK (json_valid(seed_json)),
    created_at TEXT NOT NULL,
    CHECK (
        (epoch = 0 AND source_epoch IS NULL) OR
        (epoch > 0 AND source_epoch IS NOT NULL AND source_epoch < epoch) OR
        (epoch > 0 AND reason = 'import' AND source_epoch IS NULL)
    )
);

CREATE TABLE messages (
    seq INTEGER PRIMARY KEY CHECK (seq > 0),
    message_id TEXT NOT NULL UNIQUE CHECK (length(message_id) > 0),
    epoch INTEGER NOT NULL REFERENCES context_epochs(epoch),
    run_id TEXT,
    role TEXT NOT NULL CHECK (length(role) > 0),
    source_kind TEXT NOT NULL CHECK (
        source_kind IN ('user_input', 'model', 'tool', 'runtime', 'import')
    ),
    source_id TEXT NOT NULL CHECK (length(source_id) > 0),
    integrity TEXT NOT NULL CHECK (
        integrity IN ('complete', 'partial', 'rejected')
    ),
    content_codec TEXT NOT NULL,
    format_version INTEGER NOT NULL CHECK (format_version > 0),
    content_json TEXT NOT NULL CHECK (json_valid(content_json)),
    recorded_at TEXT NOT NULL,
    commit_seq INTEGER NOT NULL REFERENCES commits(commit_seq)
);

CREATE INDEX messages_epoch_seq ON messages(epoch, seq);
CREATE INDEX messages_run_seq ON messages(run_id, seq);
CREATE INDEX messages_source ON messages(source_kind, source_id);

CREATE TRIGGER messages_no_update
BEFORE UPDATE ON messages
BEGIN
    SELECT RAISE(ABORT, 'committed messages are immutable');
END;

CREATE TRIGGER messages_no_delete
BEFORE DELETE ON messages
BEGIN
    SELECT RAISE(ABORT, 'conversation history is append-only');
END;
```

DDL 之外还必须验证：seq 与消息计数器一致；commit_seq 与提交计数器一致；新 epoch 必须是当前 epoch 的下一编号；来源引用真实存在；消息角色与 payload 相符；同一个来源槽位重试返回原消息；epoch 行、工具快照和提交事实一经确认同样不可改写。导入允许原 epoch 编号存在间隙，来源未知时保留 NULL 和导入证据，不编造父阶段；普通运行不使用该导入入口。

SQLite `schema_version`、消息 `format_version` 和提交 `facts_version` 各自描述不同格式。codec 更新集中在存储边界，不向 Agent 循环传播大量版本判断。

### 5.3 媒体与不透明内容

已知 SDK 媒体槽位可以编码为资源引用，并在模型调用前解码为 SDK 值。转换只能针对 codec 明确识别的槽位；不能递归猜测任意 JSON 字符串中的路径或 base64。

非媒体字段、内容顺序、签名、加密载荷、引用及未知原生内容必须保留。媒体回环验证内容字节、媒体元数据和必要原生语义；如编码过程规范化了 base64 表示，不能声称原始传输文本逐字节未变。需要原报文时使用独立协议归档。

不认识的 codec 不强行投影成普通文本。完整性为 partial/rejected 的消息可查询，但是否允许进入模型回放由协议投影规则决定，保存本身不赋予工具执行资格。

## 6. 三种读取与 epoch

### 6.1 原始日志

```sql
SELECT * FROM messages ORDER BY seq;
```

这是跨所有 epoch 的原始追加日志。它包括未采用输入、失败响应、工具反馈以及人工编辑前的消息，适合 Agent 调查和审计。

```sql
SELECT * FROM messages WHERE epoch = ? ORDER BY seq;
```

这是某个 epoch 的归属日志。它不等于“某次模型请求实际看到的全部消息”，也不证明每条记录都曾被模型采用。

### 6.2 历史展示

默认时间线从原始消息投影：保留内容块顺序，按需要折叠思考和工具反馈，并叠加独立的执行状态、epoch 分隔和历史编辑事实。一次消息可以生成多个卡片，也可以不生成独立可见卡片。

卡片身份使用 `(SessionId, MessageId, content_index, projection_kind)`。分页始终以消息 seq 为单位，不能用卡片数量或最后可见卡片推导游标。

界面能够查询编辑前的原始日志。隐藏旧分支是展示规则，不是物理删除。

### 6.3 模型上下文

模型上下文由 epoch seed 和已确认的采用事实恢复。执行提交使用明确的操作：

```text
EpochOpened(epoch, seed_ref)
MessagesAdopted(epoch, context_revision, ordered_message_refs)
InputApplied(input_id, epoch, context_revision)
InputNotApplied(input_id, reason)
```

这些事实引用 `messages` 中的身份，不嵌入第二份消息正文。普通模型和工具结果采用、输入状态变化及相关消息追加在同一事务完成。

`ContextRevision` 在会话内单调增加；请求固定 `(epoch, context_revision, input_watermark)`。恢复通过事实折叠及可校验 checkpoint 得到同一顺序，不要求建立每消息、每上下文的通用归属图，也不在每个请求中保存一份全量历史。

checkpoint 保存消息引用、采用水位和必要协议状态，属于可重建投影。它不会成为第二份可修改的上下文正文。恢复只读取 checkpoint 之后需要的事实，避免每次打开扫描、反序列化全部历史两遍。

### 6.4 epoch seed

seed 是有版本的有限种类初始化描述：

| 种类 | 初始内容 |
| --- | --- |
| Initial | 已记录的系统指令等初始消息引用 |
| Handoff | 指令引用、摘要消息引用、必要的未采用输入引用 |
| Recovery | 指令、带来源的恢复摘要、必要的未采用输入引用 |
| HistoryEdit | 一个已固定的有效日志前缀、指令及重发所需引用 |
| Import | 经核验的旧上下文引用及迁移来源 |

日志前缀必须绑定源 epoch、seq 边界和历史编辑水位，不能在日后重新解释成另一个范围。seed 只表达初始化，不承担任意重排或可变分支图。

引用旧消息不改变它的原始 epoch。模型采用顺序可以与日志写入顺序不同，例如采用工具结果之后再采用此前已接收的补充消息；两种顺序必须分别可解释。

当前 epoch 由 `session_meta` 和已确认的 EpochOpened 决定，不能从 `MAX(messages.epoch)` 推断。刚建立但尚无新消息的阶段，以及历史编辑后只引用旧前缀的阶段，都必须正确恢复。

## 7. `new_context`、途中输入与历史编辑

### 7.1 正常切换

1. 模型在 epoch E 产生 `new_context` 调用，先完整记录并校验该模型回合。
2. 运行时执行该 Barrier，结算当前批次并记录工具反馈。
3. 宿主验证原 Run、epoch、ContextRevision、停止状态及 Unknown 条件；有停止或未知效果时不切换上下文。
4. 一个幂等事务创建 E+1、追加摘要消息、保存摘要来源和 seed、记录上下文采用，并更新当前 epoch。
5. 同一 Run 在新的上下文继续；工具实例、预算和任务身份不因 epoch 切换而重建。

调用及反馈归 E，新的摘要归 E+1。摘要本身是一次真实的运行时注入，独立于原调用参数的消息身份；两者文本相同不代表可以合并。

重复操作 ID 只能解析到同一个 E+1。若进程在工具结算后、切换提交前退出，恢复保留已结算记录并结束中断 Run，不为了“补完”流程再次执行工具。用户 Continue 后的控制决策可以引用原摘要发起新的明确切换。

### 7.2 途中输入跨越 epoch

输入在接收事务记录原接收 epoch、固定 Run 和 InputId，立即可见。采用是后续安全边界的事实；写入 UI 不等于模型已经收到。

切换与输入采用共用会话控制器的排序。已被新请求采用的输入不能再次作为待处理输入携带。尚未采用的输入可以在新 epoch 的 seed 或下一次采用提交中引用一次，不改原消息的 epoch，不复制其正文。

禁止“先读 pending 列表，再在没有版本检查的情况下切换”。输入接受会推进输入水位并使旧计划准入失效；控制器在采用和派发时重新校验。已发请求保持原计划，新消息由后续请求采用。

示例：

| seq | 消息归属 | 事实 |
| --- | --- | --- |
| 100 | E | 模型提出上下文交接 |
| 101 | E | 用户补充输入 U，已接受但未采用 |
| 102 | E | 交接工具反馈 |
| 103 | E+1 | 交接摘要 |

U 始终是 seq 101 的消息。采用记录指出 U 进入 E+1 的哪个 revision，不在 E+1 再伪造一条“用户重新发送”。

### 7.3 迟到结果与恢复摘要

Work 在准入时固定来源 Run、epoch、请求计划和调用身份。工作观察总是保存到原归属；当前 epoch 的变化不能改变它的来源。

旧 Work 的新观察默认只是执行审计，不自动追加新上下文。如果确实向模型发出新的状态说明，该说明是新的运行时消息，具有当前目标 epoch 和对旧观察的明确引用。

恢复 Agent 使用自己的 Session 库。父会话接纳的恢复摘要在父库中记录内容和子会话来源，然后按正常切换协议创建新 epoch；父库不能仅保存一个以后可能无法读取的子库路径。

### 7.4 重发与截断

用户重发先停止并收尾受影响的运行，再验证预期历史版本和真实用户消息锚点。提交追加 `history_actions`，固定被替代的 seq 范围及来源水位，并创建 `history_edit` epoch。

默认时间线可以隐藏被替代范围；原始日志仍保留。新 epoch 的 seed 引用已核验的有效前缀，不能截断在未配对客户端调用中间。新的用户重发是一条新的输入，拥有新身份和明确的重发来源。

用户主动删除整个会话属于独立的保留/删除命令：先停止、收尾、撤销目录索引并处理导出需求，再受控移除数据库。不能把“普通重试”或“上下文压缩”当成物理删除授权。

## 8. 工具快照、图标与查询索引

### 8.1 专门记录非对话描述

| 表 | 职责 |
| --- | --- |
| `tool_snapshots` | 工具逻辑身份、定义引用、展示名称、emoji、格式版本及采集来源的不可变描述 |
| `tool_icons` | 某个快照中的图标顺序、内容引用、声明 MIME、主题、尺寸 |
| `request_tools` | 模型 Work 的 wire name、执行位置与快照之间的冻结绑定 |
| `call_index` | 消息中调用的出现位置、wire ID/name 和来源 Work 的派生索引 |
| `tool_result_index` | 反馈消息中的结果位置与 CallRef 的准确配对索引 |

工具逻辑身份使用受控结构标识内置来源、MCP 安装来源或 provider 能力。完整 JSON 只是可读描述，不再充当可变目录的主键。

快照 hash 覆盖规范化的定义、来源、展示信息及图标内容引用；不包含 WorkId、采集时间等易变数据。相同定义对象和资源可以复用。快照不是可执行工具实例，也不包含活动资源句柄或凭据。

`tool_icons` 的逻辑字段为：

```text
snapshot_hash, position, blob_hash, declared_mime_type, theme, sizes
```

其中 `(snapshot_hash, position)` 唯一，blob_hash 是外键。emoji 也移入快照，不再出现在每条消息的 `ext_data.tool_calls`。

### 8.2 在请求前冻结

冻结请求计划时，将实际暴露给模型的 wire name 和工具快照保存到 `request_tools`。收到调用后，使用原模型 Work 的冻结绑定解析展示和执行，不查询当前工具目录。

```text
消息中的 CallRef
    -> 来源模型 Work 的 request_tools
    -> tool_snapshots
    -> tool_icons
    -> resource_blobs
```

未知工具名或无效响应仍可原样记录；绑定缺失明确表示未知，展示采用稳定的通用回退，不伪造内置来源，也不派发到新近注册的同名工具。

更新、停用或卸载工具不修改旧快照。历史查询无需启动 Agent、连接 MCP 或重新加载插件。前端按主题选择同一快照的图标集合；“稳定展示”指相同主题和相同投影规则下不受当前目录变化影响。

图标获取失败不阻塞工具执行。此时固定只有回退展示的快照；之后捕获成功产生新的快照供后续请求使用，不悄悄替换已被历史引用的图片。

### 8.3 图标来源和当前目录

当前工具目录是运行配置/发现结果，不是历史权威。可以保留独立的当前目录索引，但不能按 origin 覆盖历史快照。

URL 是采集来源，图片字节的内容 hash 才是资源身份。相同 URL 返回新图片会生成新的资源；相同图片来自不同 URL 可以共享字节。来源与获取时刻属于采集审计，不被描述成调用当时已成功捕获的图片。

调用和结果索引可以从消息、来源关系和冻结计划重建，不复制参数或返回正文。重建必须在受控维护事务中校验完整关联；查询不得边读边猜测并写回历史。匹配不再依赖“扫描同一 Run 内的结果，再取最近一个同名 wire ID”。

## 9. 会话内资源

本方案选择会话库内的内容寻址 BLOB 作为持久资源的默认存储，使会话备份和历史展示具有完整闭包。每个会话内部去重；跨会话去重不是权威存储的前提。

`resource_blobs(hash, byte_length, data)` 保存不可变字节。MIME、主题、尺寸和使用位置属于引用描述：同一字节可以被不同用途引用，不能因为描述不同而重复保存内容。

显式引用包括 `message_blob_refs`、图标外键、工作结果/协议归档引用以及仍需保留的 checkpoint/seed 依赖。引用位置由 codec 描述并验证，不能让任意字符串伪装成资源引用。

消息和资源可以在同一数据库事务中确认。大型资源采用受控流式暂存和去重提交，只有完整校验的资源才能建立正式引用；分块属于资源的物理实现，不增加对话内容块主表。大小限制必须明确失败或由工具产生明确的截断结果，不能在存储层静默截断消息。

`private/`、运行中 stdout 文件、浏览器临时目录等仍可位于库外。这些是工作文件；一旦消息声明持久附件，就必须将其纳入库内资源。普通输出字符串中出现的路径不自动变成附件。

回收只针对无任何保留引用、无进行中写入保护的资源与可丢弃预览/诊断对象。原始消息和仍有历史引用的工具快照不会因当前目录停用而回收。回收与新增引用共用受控写入边界，不采用不可靠的独立文件扫描或跨库引用计数。

## 10. 执行审计与 Journal

### 10.1 概念分开，载荷复用

| 记录 | 保存内容 |
| --- | --- |
| `inputs` | 接收回执、消息引用、固定目标和采用/未采用事实的查询状态 |
| `runs` / 运行结果 | 生命周期及最终回答的消息引用 |
| `request_manifests` | 模型 Work 的上下文版本、输入水位、模型及参数/工具计划引用 |
| `work_records` | Work 准入身份、原 epoch、原 Run 和工作类型 |
| `work_observations` | 已知结局、未执行、未知效果及后来获得的证据 |
| `protocol_records` | 必要的版本化原生归档和独立诊断报文引用 |
| `context_checkpoints` | 经源水位校验的上下文采用投影 |

模型 attempt 就是模型 Work，不再增加平行的 AttemptId。外部实际执行与对话中的 CallRef 通过 Work 关联；同一个合法重试策略下可以有多个 Work，但每次实际尝试有自己的准入和结局。

正常情况下实际结果与模型反馈可以共享资源载荷。若工具格式化过结果，或者模型先收到 Unknown 而后台后来取得实际结果，两者是不同事实，不能为了去重合并。后来发现成功时追加证据，原反馈、原 Run 终态和旧上下文不改写。

同一合法模型回放范围内，客户端调用在继续请求前必须获得唯一对应的最终工具反馈。进度和迟到证据不是第二条同 ID 的协议结果。provider 内置工具的原生记录保留在消息/协议归档中，不因出现一个工具名称就生成本地执行。

### 10.2 以引用提交

Journal 的消息、工作观察和采用事实使用引用，例如：

```text
InputAccepted(input_id, message_ref)
ModelObserved(work_id, message_refs)
ToolObserved(work_id, observation_ref)
MessagesAdopted(epoch, revision, message_refs)
EpochOpened(epoch, seed_ref)
RunFinished(run_id, outcome_ref, answer_message_refs)
```

消息正文由 `messages` 拥有；工作原始载荷由工作观察/资源记录拥有；快照由快照表拥有。`commits.facts_json` 不再为 WorkSettled、MessagesApplied 和上下文 checkpoint 反复嵌入完整 Message 与完整 CompletionResponse。

该划分不要求 SDK 响应退化为自造摘要。必要的原生块仍由消息 codec 保留；调用诊断、usage、endpoint、模型参数、执行阶段等从消息 `ext_data` 迁到相应记录。原始传输报文按独立保留策略管理，不能删掉解码消息所依赖的原生载荷。

### 10.3 Agent 边界

Agent 内核继续提交执行观察和采用意图，持有内存中的 SDK Message 与纯值引用；不导入 SQLite、Session DTO、图标、BLOB 读取或产品通知。

宿主适配器分配/核验日志引用、执行 codec、保存快照与资源，并实现 Journal 的恢复。返回回执后才推进公开的内存状态。工作记录端口只拥有原 Work 的结算权，没有切换 epoch、编辑其他消息或关闭根工具域的权限。

## 11. 写入、流式记录和恢复

### 11.1 唯一写入路径

每个会话有一个受监督提交器，短事务写入；只读查询使用独立快照。宿主持有该库的写入所有权，多个 UI 或 Agent 历史读取不会各自创建写入者。WAL 与持久化设置在存储适配器中明确配置，验收要覆盖受支持平台的实际故障行为。

```text
验证命令指纹、来源、epoch/revision 和引用
    -> BEGIN
    -> 写完整提交事实、消息、快照、资源及必要投影
    -> 推进提交/消息计数器
    -> 保存幂等回执和 outbox
    -> COMMIT
    -> 返回回执，发布轻量失效提示
```

没有网络、工具执行或图标下载发生在写事务内。同一个命令键绑定同一个规范化指纹；同参返回原回执，异参拒绝。连接断开不取消已接纳提交；COMMIT 回执未知时查询同一键，不重新执行模型或工具。

同步读索引参与原子提交是为了查询完整性；异步全局索引不能阻塞本会话正常记录。

### 11.2 流式预览

预览以模型 WorkId 归属，使用独立的有序增量记录和游标，不能不断 UPDATE 一条正式消息。对客户端查询可见的增量先确认持久化；有界缓冲、批量写入和背压由适配器负责。

正常结束时封存完整 SDK 消息；失败或进程丢失时，把实际可恢复的部分封存为 partial/rejected 消息及失败观察。零内容失败只记录工作失败，不伪造空助手回复。空 Continue 是控制命令，也不伪造用户正文。

预览封存身份唯一，重复结束或恢复不追加第二条消息。恢复不把未完成的参数或签名补成有效调用。正式消息及必要原生载荷确认后，预览分片按保留规则回收。

### 11.3 崩溃恢复

恢复顺序为：核验库身份和格式，取得独占写入权，加载当前 epoch 与有效 checkpoint，折叠后续事实，处理未采用输入及未结算 Work，确认恢复提交，再开放新执行准入。

已经结算但尚未采用的观察只修复记录/采用状态，不执行外部操作。已确认未准入的工作记录 NotExecuted；已存在派发意图而缺少可信结局的工作保留 Unknown。不能把旧进程结束推定为远端已取消。

历史查询无需启动 Agent。只读打开不初始化新库、不在读取中迁移、修补或删除消息。版本不支持及损坏有明确诊断；完整性修复是受控维护动作。

## 12. 全局索引与多客户端

### 12.1 本库 outbox 到全局投影

本库 outbox 与事实同事务保存，键至少带 SessionId、StoreGeneration、CommitSeq 和受影响的消息/运行身份。消费者以同一身份幂等更新全局摘要或搜索索引，成功后确认本库投递进度；确认丢失只导致重投，不产生新对话。

全局投影保存每个会话的已应用水位。全局库暂时不可用时本会话继续记录，索引恢复后补齐。序号缺口、代次变化或投影保留范围过期时重建索引，不能直接跳到最新水位伪装完整。

会话路由、项目归属等产品权威仍由全局库管理。会话创建使用持久创建意图保留固定 SessionId：初始化本库并记录首个输入回执，再将全局路由标为可用。中途退出按同一创建键恢复；初始输入不能因重试创建第二个库或发送两次。导入/删除同样有明确阶段和可恢复回执，不假装是两库原子事务。

### 12.2 WebSocket 与查询

客户端先建立订阅并收到 ready 屏障，再取得首个查询快照。广播只包含失效键和来源水位，正文、图标和结果通过查询获得。

消息查询和时间线查询返回同一读事务的 `as_of_commit`；请求最低水位不可满足时返回重同步要求。跨会话的全局摘要水位不能冒充某个会话库的水位。

分页游标至少绑定 SessionId、StoreGeneration、过滤条件、上界 seq、锚点及历史展示版本。并发追加不改变已固定的旧页范围；历史编辑或恢复换代时明确作废旧游标。迟到的页面和预览响应按客户端查询代次拒绝。

反馈或工作状态变化通过 CallRef 定位原助手消息，通知其投影失效，不需要修改助手消息。时间线 DTO 返回已解析的快照身份、图标资源引用和独立工作状态，移除前端按当前 origin 补查历史图标的流程。

工具详情可以同时提供“当时反馈”与“实际执行观察”，字段含义明确，不以新实际结果覆盖旧反馈文本。资源地址由当前服务生成，历史表不保存机器绝对路径或某次运行的主机端口。

## 13. 自然的历史查询与导出

Agent 可以直接读取本会话 SQLite 的消息日志。`search_conversation` 提供当前实际 schema 和只读查询能力，常见查询不要求拼接执行审计表：

```sql
SELECT seq, epoch, role, source_kind, content_json
FROM messages
WHERE seq < ?
ORDER BY seq DESC
LIMIT ?;
```

提供派生的文本检索视图/索引，覆盖可解释的正文、推理和调用名称；索引不改变完整 JSON，也不把不透明原生载荷猜成文本。按消息 ID 获取完整记录、按 epoch 获取归属日志、查询某次模型实际采用的上下文是三个明确入口。

工具详情通过 CallRef 精确定位，不扫描和猜测。SQL 查询始终只读、有界；只读连接不能通过 Agent 工具取得宿主写入能力。跨会话历史访问仍须经过宿主授权，不能因为知道一个路径就默认授权。

导出在已确认快照上进行，包含消息、epoch、来源、必要执行记录、被引用的工具快照和资源，以及版本说明。只导出一条会话不要求导出整个全局库；父子会话作为可选的会话集合导出。恢复/克隆有明确的会话身份与 StoreGeneration 处理，不带回原进程的活跃所有权。

## 14. 当前代码映射与清理目标

| 当前入口 | 重构要求 |
| --- | --- |
| [SessionStore](../crates/dolores-infra/src/storage/session.rs) | 保留每会话布局，分离只读打开、宿主写入和显式迁移 |
| [ConversationData](../crates/dolores-infra/src/database/model/conversation.rs) | 一条完整消息的不可变记录，codec、资源和 SQL 分模块 |
| [对话读取](../crates/dolores-infra/src/storage/conversation/reader.rs) | seq/epoch、固定范围分页、请求采用上下文和 CallRef 精确查询；旧 CRUD 已删除 |
| [SQLite Journal](../crates/dolores-infra/src/agent/journal.rs) | 消息、观察、采用改为引用提交；去掉重复消息正文与双重全量扫描 |
| [恢复](../crates/dolores-infra/src/agent/journal_recovery.rs) | checkpoint + 后续事实，保持 Unknown 与已采用状态 |
| [模型端口](../crates/dolores-infra/src/agent/model_port/mod.rs) | 请求前固定 manifest 与工具快照，协议元数据移出消息 |
| [当前工具目录](../crates/dolores-infra/src/database/model/tool_catalog.rs) | 当前目录与不可变历史快照分开，图标成为独立关系 |
| [工具结局](../crates/dolores-infra/src/database/model/tool_invocation.rs) | 独立观察与结构化来源，不再借消息 ext_data 承担执行记录 |
| [时间线投影](../crates/dolores-server/src/api/projection.rs) | 完整消息按有序块投影，使用固定快照与明确调用索引 |
| [前端图标补查](../apps/sidecar/src/features/chat/utils.ts) | 删除按可变目录 origin 补齐历史的流程，按资源身份缓存 |
| 原单库原型 `crates/dolores-infra/src/store` | 已删除，同时删除未采用的 core commit/identity 模型及原型专属测试 |

建议在 infra 中按 `schema`、`codec`、`writer`、`reader`、`epochs`、`tool_snapshots`、`resources`、`migration` 划分模块。命名和文件数服从职责，不把所有转换继续加入一个 conversation.rs。

需要退出普通业务路径的能力包括 `update_ext_data`、`clear_ext_data`、修改消息 final-response 标志、物理 truncate、按可变来源解析历史图标，以及从读取接口自动执行 schema 初始化。兼容转换只存在于显式迁移或版本化 codec 边界，不常驻执行核心。

## 15. 数据迁移

### 15.1 生命周期

迁移针对单个会话执行：停止接纳该会话的新执行，收尾并取得排他写入权，创建一致备份，以只读快照读取旧库，在临时新库中转换和校验，再受控替换。替换步骤保留版本清单与恢复标记，失败可回到原库，不运行两个正式写入路径。

该库的输入、控制器和工作结算写者都必须收尾，不能只等 UI 或某个 Run 的返回值。子会话迁移不能关闭父子共享的根工具域；无法取得完整写入所有权时不替换文件。

SQLite WAL、打开的读写连接和平台文件替换语义必须纳入实现。只读历史接口不能悄悄触发迁移；格式不支持时给出明确状态。

### 15.2 记录与来源

- 保留现存消息的顺序和原 seq 间隙，可沿用旧 `id` 作为 seq；为缺失的 MessageId 生成稳定迁移映射并保存清单。
- 保留 epoch、时间、真实 Run 归属、合成消息来源、内容顺序及已有原生信息；无法确定的来源显式标为 import，不按时间猜 Run。
- 将工具 emoji/来源、usage、protocol、runtime 等旧 ext_data 分类迁入快照、请求或工作记录；未识别内容保存在带版本的迁移归档，不能静默丢弃。
- 导入 `agent_commits`、已结算工作、输入回执和当前上下文状态，改为引用；历史命令键仍能解析原回执，不因格式变化重放执行。
- 旧日志中的已删除消息如果只残留在 Journal，保留原归档和可证明的来源，不能作为“现在新发生的消息”追加以伪造原时间线。能否恢复原位置单独核验。
- 明确标记不完整或无效响应，恢复后的第一次 Continue 仍遵守协议投影与 Unknown 约束。

### 15.3 图标与资源

旧消息通常只有 emoji 和 origin，旧目录保存的图片未必是调用时版本。迁移不能宣称已经恢复精确历史图标。

可确认的当时描述固化为快照；只有当前目录描述的，记录 `imported_current_catalog` 来源；缺失的使用固定回退，并保留未知状态。迁移后不再让当前目录继续改变这些快照。旧 data URI 或已存在媒体转换为 BLOB 并校验内容；需要网络才能取得的资源不能冒充原始已捕获内容。

### 15.4 切换门槛

校验消息数量与顺序、逐条语义回环、epoch 来源、有效上下文、输入回执、工具配对、资源 hash 和外键。生成可检查的迁移报告，区分精确恢复、可解释转换和原本缺失的数据。

新库启用时更换 StoreGeneration，失效旧缓存和游标；全局读索引按新代次重建。单库校验失败只阻止该会话切换，不破坏其他会话，也不删除备份。

## 16. 实施顺序

| 阶段 | 交付与退出条件 |
| --- | --- |
| P0 契约 | 固定身份、codec、epoch seed、引用提交和不变量；给出正反例 |
| P1 会话存储 | 新 schema、唯一提交器、只读查询、BLOB 和回执通过事务/故障测试 |
| P2 执行映射 | Journal、模型计划和工作观察使用引用；不复制正文，Agent 保持纯接口 |
| P3 上下文动作 | `new_context`、途中输入、恢复和非删除重发通过竞争与崩溃测试 |
| P4 工具展示 | 快照、独立图标表、调用/结果索引和服务投影完整接通 |
| P5 客户端与全局 | 有水位查询、资源端点、轻量通知、补投影和前端窗口一致性接通 |
| P6 迁移与清理 | 真实旧库只读演练、备份恢复、导出往返通过；删除旧写路径与未采用原型 |

阶段可以在独立测试目录验证，但正式会话只使用一套权威写入路径。不以新表存在、局部测试通过或前端可显示来宣布完成。

## 17. 验证计划与证明范围

### 17.1 可构造的检查

| 场景 | 预期 |
| --- | --- |
| 一条消息交错包含推理、正文、多个工具和图片 | 存储解码后顺序与原生语义保留；没有首块类型误分类 |
| 相同文本两次真实发送 / 同命令重试 | 前者是两条消息，后者只有原消息和原回执 |
| 更新时间、工具目录或系统主题 | seq 不重排；相同主题下历史图标不受目录变化影响 |
| 一个 Run 切换 epoch / 多个 Run 共用 epoch | 归属、预算和任务状态各自正确 |
| epoch 切换时接收补充输入 | 接收一次、采用一次、原记录不改写 |
| 停止/Unknown 与上下文切换竞争 | 关闭准入优先，旧历史和未知效果保留 |
| 旧 Work 在新 epoch 获得证据 | 只记录原归属观察，不污染新上下文 |
| 工具改名、换图标、MCP 停用或卸载 | 原快照与图片仍能查询，查看历史不启动工具 |
| 相同 wire ID 出现在不同请求中 | CallRef 区分；结果准确关联，不扫描最近候选 |
| 重复 wire ID / 未完成参数 / 原生托管工具 | 原始观察保留，不误派发本地工具 |
| Unknown 反馈之后确认成功 | 对话反馈不变，新增实际证据可见 |
| 媒体、native 和 opaque 载荷回环 | 已知槽位内容不丢失，未知载荷不被猜测改写 |
| 接收/结算/采用/切换各提交点崩溃 | 同一键可解析，内容和引用没有半份成功 |
| 图标/附件写入时中断或执行资源回收 | 无悬空正式引用，不删除仍被历史使用的内容 |
| 流结束和恢复同时封存预览 | 正式消息最多一次，未完成工具不执行 |
| 历史编辑、分页、实时更新和会话切换交错 | 原始日志不丢；新旧查询代次不混合 |
| 全局库不可用或 outbox 确认丢失 | 本库可记录；索引恢复后幂等补齐 |
| 创建会话后、标记全局可用前退出 | 恢复同一个会话和首个输入，不重复执行 |
| 备份恢复、迁移失败、导出后离线打开 | 数据归属可核验，游标换代，资源闭包完整 |
| 旧库历史图标版本无法确定 | 保留来源与未知状态，不伪造历史 |

测试层次包括：codec 属性测试、SQL 外键/唯一性测试、Agent 端口契约测试、各协议本地 HTTP/SSE 夹具、文件/事务故障注入、服务通知与分页测试，以及桌面和浏览器多客户端端到端测试。

### 17.2 形式化模型

用有限状态模型描述接收、采用、准入、结算、切换、COMMIT、回执丢失和崩溃恢复。最低验证目标为 D02、D04、D05、D07、D08、D10、D12、D13、D15–D17。

至少设置以下负对照：允许覆盖消息、在切换时重标 pending 输入、按当前目录解析图标、COMMIT 前发布成功、恢复重放工具、回收仍被快照引用的资源。每个负对照必须产生具体反例。

静态论证使用明确前提：引用图的目标在同一提交中存在；快照和消息不可变；请求绑定固定；恢复仅折叠记录；外部工作遵守准入/结算契约。在这些前提下，可以分别证明追加不会改变旧前缀、工具更新不会改变历史绑定、重复提交不会生成新消息，以及切换不会重写旧 epoch。

有界模型不等于无限状态证明，也不证明任意宿主插件或远端系统的行为。实施记录必须分别列出已验证代码、实际故障注入结果、平台验收及仍依赖的外部契约。

### 17.3 本次设计文档校验

2026-10-29 已用内存 SQLite 执行第 5 节核心 DDL，检查消息顺序、旧 epoch 的迟到追加、内容块 JSON 顺序、外键完整性，以及修改/删除消息、重复身份、非法 JSON、悬空 epoch、非法当前 epoch 和自引用 epoch 共 7 项拒绝场景。本文 15 个本地链接及 6 份关联文档的新方案入口已核对，差异空白检查通过。

这些是设计阶段的校验结果。本次实施另有实际代码、故障恢复与客户端验证，见第 18 节。


## 18. 实施记录（2026-10-29）

### 18.1 正式数据路径

正式存储位于 [storage/conversation](../crates/dolores-infra/src/storage/conversation/mod.rs)，按 schema、codec、resources、records、facts、reader、snapshots、preview、maintenance 和 migration 分工。原 `ConversationData` 现在是读取投影；它没有通用 upsert、内容更新或删除接口。显式 `append_import` 是维护入口，使用相同会话所有权锁并按消息身份幂等；正常执行由 Journal 提交。消息表本身不存在工具图标、首块类型、final-response 标志或 `ext_data` 列。

- `RecordedMessage` 在观察产生时获得稳定身份；接收输入以 InputId 作为消息身份。记录、采用和重开沿用同一身份，完整 SDK 消息只由日志拥有。
- `commits` 和工作观察保存消息/资源引用。请求参数、必要协议元信息、原始传输诊断、usage 和实际执行载荷各有独立归属，不在每次采用和 checkpoint 中复制完整消息或 CompletionResponse。诊断默认保留，回放直接使用消息中的原生块。接收附件时保存完整原始文档/媒体，模型端按已记录的投影版本生成可重建的本地工作文件；不把私有文件路径当作唯一持久内容。
- `request_manifests` 固定实际请求的上下文 revision、输入水位、参数与工具计划。`reader::request_context` 查询实际采用的引用，区别于读取某个 epoch 中所有观察。
- `session_meta.current_epoch` 是当前上下文的权威，空 epoch 也有效。`new_context`/recovery 的摘要可以先记录到 `prepared_handoff` 预留 epoch；只有采用提交推进当前 epoch。被放弃的预留允许留下编号间隙。系统定义改变通过 `definition_change` 产生新的系统消息与 epoch，旧系统消息保留。
- `CallRef = (MessageId, content_index)` 精确关联调用、反馈与所有准入 Work；wire ID 可以跨请求重复。迟到的实际执行结果进入内容寻址的 `tool_invocations`，单独提交并推进水位，不覆盖模型收到的 Unknown 反馈。详情提供独立的 `actualExecutions` 列表。
- 冻结工具计划发生在模型请求前。历史展示使用会话内快照和图标 BLOB；图片抓取有时间/大小边界，失败时固定回退。前端不再按当前 origin 补查历史图标，资源 URL 根据当前连接的服务器解析。
- 流式预览以 WorkId 和数据库代次归属，增量持久化后才通知客户端。正常结算封存正式消息并清理预览；进程丢失时只封存实际可恢复的部分，采用稳定的 Work 消息身份防止重复。无效/未完成调用不因恢复而被派发，也不会被伪造为已经执行过的工具。

消息、已打开的 epoch、工具绑定、图标、实际执行证据和内容寻址载荷有相应的不可变约束。SQLite 使用 WAL、外键与 FULL 同步。Journal 关闭等待当前提交结束，明确解锁后才确认释放所有权；历史读取使用独立只读连接，不创建、迁移或修补数据库。

### 18.2 历史、资源与客户端

重发从真正的用户消息开始，按原接收边界重建采用上下文；保留调用所需的已记录反馈。提交同时追加历史遮罩、新 epoch 和新 checkpoint。历史编辑接受命令键与预期历史版本，重试不会再次删除范围；旧游标和过期锚点要求重同步。原消息、旧反馈和旧请求上下文仍可查询。

时间线游标绑定 SessionId、StoreGeneration、过滤规则、固定 seq 上界、锚点和历史展示版本。页面及其工具反馈在同一读事务内解析，并返回 `snapshot.asOfCommit`。时间线与请求上下文查询支持可选的 `minimum: { generation, commitSeq }`，无法满足时返回 `resync_required`。前端检查会话查询代次、历史版本、提交水位和预览游标，拒绝迟到响应；WebSocket ready 屏障继续先于第一次查询。

会话整体失效通知不使用虚构的消息编号；即时发布、outbox 重放和补投影统一携带会话代次及提交水位。客户端合并通知时，整体刷新优先于单条消息刷新，不能因同批通知含有消息 ID 而缩小刷新范围。预览页面在同一读事务中返回 `source` 水位；Work 结算或切换后，客户端先加载满足该水位的正式时间线，再替换旧预览。加载失败时保留已显示的预览；重连和窗口重新可见也遵循这一交接顺序。

`resource_blobs` 和显式 `resource_links` 形成库内资源闭包。回收在写事务中计算传递可达性，不删除消息、历史快照和仍被请求、协议、工作、归档或图标引用的载荷。已知媒体槽位由版本化 codec 外置；native、opaque 和工具参数不按 JSON 外形猜测改写。SDK 解码如果导致信息损失，读取明确报错。

已接通的服务入口包括：

| 入口 | 用途 |
| --- | --- |
| `POST /api/load_session_timeline` / `load_session_timeline_before` | 同快照时间线和固定范围分页 |
| `POST /api/load_session_timeline_entries` | 精确失效记录及其工具所属消息的刷新 |
| `POST /api/conversation_request_context` | 按 SessionId、RunId、step 查询实际采用的上下文 |
| `POST /api/load_session_stream_preview` | 带 Work/代次游标的持久预览增量 |
| `GET /api/sessions/{session}/resources/{hash}` | 被消息或历史图标引用的本地资源 |
| `GET /api/sessions/{session}/storage` | 存储版本和读取水位 |
| `GET /api/sessions/{session}/archive` | 单会话自包含 SQLite 导出 |
| `POST /api/conversation_archive?commandKey=…&name=…` | SQLite 二进制导入；同一键和内容解析同一会话 |

### 18.3 跨库生命周期与迁移

会话创建先持久保留固定 SessionId、首条输入意图与创建计划，再建立本库、注册路由并确认接收输入，最后公开会话列表中的可用路由，并清除全局创建意图中的临时输入载荷和计划。启动维护会补齐中断的创建和导入；它保存首条输入并记录 process_lost，不自动启动模型或工具。首次输入已确认接收的重试解析原回执。

会话 outbox 与本库提交同事务保存，轻量通知携带数据库代次及提交水位。全局投影记录各会话已应用水位；服务级监督任务与 Journal 消费器均可幂等补投影。即便本库 delivered 标记已经存在，全局投影缺失或换代也能从权威会话库重建。

旧格式只在显式启动维护中转换：取得会话锁、确认 WAL 可检查点、生成一致备份，在临时库中转换并逐条校验，再通过准备标记替换文件。转换按消息和提交流式进行，不把整份旧 Journal 反复展开到内存。保留 seq 间隙、原 epoch、时间、输入回执和消息语义；旧工具绑定记录迁移来源，不能恢复的历史图标不伪装为当时版本。旧 Journal 独有的已删除记录进入归档；不能无损解释的旧编码和媒体另有归档。每库产生迁移报告，失败保留原库和备份，并隔离到该会话。

原单库 Store、core commit/identity 原型及其专属测试已退出；旧媒体写入、消息内容修改、物理 truncate、历史图标补查和内存流缓存已删除。父子 Agent 的工具域继承与资源关闭契约保持原有内核边界，各自对话仍在各自 SQLite 中。

### 18.4 验证与边界

实施验证覆盖 codec/资源闭包、不可变约束、接收与采用、旧 epoch 迟到结算、Journal 引用重开、预览恢复、重发、固定范围游标、请求采用上下文、图标版本、迟到实际证据、投影重建、创建恢复、导入导出及多协议交错推理。

| 验证 | 结果 |
| --- | --- |
| `cargo test -p dolores-core -p dolores-infra -p dolores-server --offline` | 330 项通过；默认忽略的历史库演练另行执行，联网 uv/Python 安装测试未运行 |
| `cargo test -p dolores-infra storage::conversation --lib --offline -- --include-ignored`，显式提供临时历史库副本目录 | 18 项专项通过，包含两份历史数据库演练 |
| Sidecar `npm test` | 107 项通过 |
| Sidecar `npm run build` | Svelte 检查 0 错误/0 警告，Vite 构建通过 |
| Sidecar `node --test tests/browser.test.mjs` | 32 项端到端测试通过 |
| `cargo check -p dolores-sidecar -p dolores-tui --release --offline` | Linux 桌面与 TUI release 检查通过 |
| `git diff --check`、文档本地链接检查 | 通过 |

Rust 验证使用工作区现有 Fedora 开发容器及离线依赖。Vite 仍提示已有的大包体积，部分既有底层模块仍有编译警告；本次没有将这些检查描述为发布包或跨平台实机验收。

两份已有旧会话数据库通过只读备份复制到临时目录，完成迁移、资源与外键校验、上下文恢复和 Journal 重开；原始数据库未被修改。演练测试通过 `DOLORES_LEGACY_FIXTURE_DIR` 显式指定副本目录，默认忽略，避免普通测试访问个人数据。

[有界状态模型](experiments/conversation-storage/README.md) 探索 270 个状态、615 条迁移，七个负对照均有反例。它是协议抽象的有限检查，不能推导整个应用在所有平台和任意外部工具下的无限状态正确性。当前实际验证环境为 Linux；Windows/macOS 的掉电、文件系统和桌面交互行为不在本次实机验收范围内。


2026-10-29：时间线页面及定点消息查询附带同一 SQLite 快照内的最新 `run`。其 `resolution` 使用 Core 的统一收尾判定；没有完成结算时为 `null`。`model_message_data.complete` 只表明该模型回合提出完成，`message_answers` 只索引通过宿主回复策略且 Run 实际成功结算的回答。已封存消息不代表 Run 成功，Continue 不再读取 `is_end` 推断终态。
