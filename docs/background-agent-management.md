# 后台 Agent 管理

状态：已实施。日期：2026-11-02。

标题栏的 **Background agents** 按钮是桌面、独立会话窗口和 Web 共用的入口。徽标统计正在执行或等待的 Agent；展开页面后按根会话展示完整父子关系、标题、最新正式任务、身份、活动状态与最近 Run 的结果。列表支持搜索、仅看活跃任务及按根会话分页。

## 数据边界

- 全局会话索引提供身份、标题与父子关系；活跃 Actor 的 Run 快照提供执行、等待、空闲与关闭中的状态。历史结果从各会话 SQLite 读取，使用 `RunOutcome.resolution()`。
- `Idle` 表示实例仍在、当前 Run 已结算；`Closed` 表示当前无存活实例。等待用户、等待协作消息、等待子 Agent 都计入活跃徽标。关闭过程未完成时继续显示 Closing。
- 正式任务来自最新的 User/Delegation 输入，普通协作消息与 RuntimeNotice 不覆盖任务。列表只读取索引中的有界摘要，不加载媒体或完整大文本。
- 查看记录不调用 `open_session`、启动 Actor、替换模型或重新装配工具。观察视图不获得协作或取消权限。

## 事件与查询

`AgentHandle.subscribe_activity()` 提供易失的变更信号，消费者再读取当前 Run。宿主将其转换为只含会话身份的 `agent_activity` 广播；持久事实继续使用原有日志通知。观察者不参与执行正确性，不延长 Agent 生命周期。

前端先订阅共享 WebSocket，再首次查询；收到通知后合并查询，断线重连和页面恢复可见时重新读取权威状态。请求中的筛选、分页与选中身份有修订检查，晚到的查询不能覆盖新选择。

| API | 参数与结果 |
| --- | --- |
| `agent_overview` | `request: { offset, limit, query, activeOnly, selectedAgentId }`；全局计数、根会话分页、全部后代及选中节点 |
| `agent_conversation` | `{ sessionId, cursor, known? }`；同一读取快照下的已提交消息窗口与流式增量 |
| `load_session_timeline_before` | 复用原有带代次和历史修订的向前游标，逐页读取完整历史 |

`agent_overview` 默认每页 20 个根会话，最多 50 个。搜索匹配会话/Agent 标题及 ID，命中后保留完整父子树。计数不受筛选和分页影响；选中节点可以独立于当前列表页继续观察。某一会话记录损坏或不可用时保留节点与错误，不把整个列表变为空白。

`agent_conversation` 在一个 SQLite 只读事务中查询 canonical timeline 和 preview。`known` 匹配已提交修订时省略重复消息，仅返回流式增量；提交发生后，同一响应同时返回正式消息并移除旧预览，避免两个独立查询之间出现缺失或重复。该接口沿用现有日志 codec、流游标及文件引用，不创建第二份消息存储。

## 前端模块

- `features/agents/overviewState.svelte.ts`：统一列表与标题栏徽标的订阅、查询和过期响应隔离。
- `AgentManagementView.svelte`、`AgentStatus.svelte`、`presentation.ts`：父子树、筛选、分页和状态展示；宽屏并列查看，窄屏切换列表和对话。
- `conversationState.svelte.ts`、`ReadOnlyConversation.svelte`：每个观察窗口独立的只读消息窗口、流游标、错误重试与生命周期。
- `features/chat/ConversationTimeline.svelte`：主会话与观察视图共用的虚拟滚动、历史锚点、流式渲染和跟随最新消息。向上滚动暂停跟随，点击向下按钮恢复。

原有会话内 Agents 面板、历史 Child sessions 页面和工具详情里的子 Agent 对话都复用只读组件。后台页面与主聊天各自保留草稿、窗口和流游标；切换 Agent 时丢弃旧请求，返回聊天时保留草稿并刷新日志。

RPC 调度在入口对 Future 装箱，避免新增查询扩大 HTTP 嵌套 Future 的栈帧。

## 验证

自动化覆盖了真实 SQLite 的跨会话父子关系、根分页、正式任务来源、历史查询不启动 Actor；真实 Responses 父子协作的运行与结算状态；内核等待、恢复、结束和关闭的变更通知；以及浏览器中的窄屏导航、状态与重连刷新、任务筛选、分页、旧请求隔离、思考和正文流式展示、提交衔接、完整历史加载、暂停/恢复跟随与草稿保留。

验证使用临时数据和模拟 provider。编译检查与 Chromium 视口验证不代替其他操作系统和移动设备的实机验收。
