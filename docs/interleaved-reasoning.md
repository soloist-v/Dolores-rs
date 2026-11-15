# 统一模型响应与交错推理

日期：2026-10-29。生产实现，补充 [Agent 执行内核](agent-runtime-redesign.md)。

后续持久化布局见 [会话日志重构方案](conversation-storage-redesign.md)：每会话 SQLite、完整消息按时序追加、epoch 分组、工具展示与执行审计分离。该存储方案已实施；本文的协议保留、校验、停止和采用顺序仍是必须维持的契约。

## 模型

普通回答、推理后调用工具、推理与工具交替、provider 托管工具续传，共用一个 Run 和同一个控制器。没有 normal/interleaved 两个执行器，也没有失败后切换模式重放调用。是否产生推理、工具以及它们的排列由模型协议决定；思考强度继续通过模型设置配置。

宿主每次取得完整响应，保存原始有序 SDK 消息，再执行其中的客户端工具调用。工具结果可靠结算并进入上下文后，才请求下一次模型响应。同一批调用的结果排在工具附加的合成用户内容之前，并以一个原子上下文提交采用；恢复使用同一排序规则，防止只采用结果却丢失附加内容。推理片段、正文和客户端调用允许在同一条消息中共存；正文不是工具执行的前置条件。provider 内置工具由 provider 执行，其原生记录作为 SDK 内容保留，不进入本地 dispatcher。

`ModelObservation` 是受校验的不可变值，只有 `message` 与 `decision`；构造和反序列化使用同一校验。调用与答案都从消息派生，不再分别保存可相互矛盾的 calls/final_answer。内部元数据盖章只能修改宿主记录元数据，不改变 SDK 消息。

| decision | 客户端调用 | 行为 |
| --- | --- | --- |
| Complete | 必须为空 | 结束本轮，最终文本从 Text 内容导出 |
| Tools | 必须非空且身份唯一 | 执行并结算调用，再请求模型 |
| Continue | 必须为空 | 按 provider 协议续传，同样计入 Run 预算 |
| Limited | 可包含已观察调用 | 关闭 Run 准入，未执行调用也可靠记录对应错误结果 |

所有模型响应必须是 assistant 消息。reasoning 中的命令、JSON 或工具名称只是文本。校验完整提供方响应中的客户端调用 ID，防止 SDK 合并重复 ID 后掩盖原始歧义。无效响应保留审计但标记 Aborted，不作为下一次请求的可执行历史重放。

`AgentPolicy` 接受只读响应，只返回 Proceed、Limit、Reject；它不能修改协议决策、调用参数或将待执行工具改成 Completed。策略实现仍须遵守不执行外部操作的端口契约，这不是 Rust 类型系统对任意宿主代码的沙箱保证。

## 结算与控制

每个工具工作在其 WorkSettled 提交之前形成一份有且仅有一个匹配 call ID、工具名称的结果。参数非完整 JSON 对象时不进入宿主执行器。停止、策略拒绝、预算结束、途中输入使准入失效时，也返回并持久化对应的未执行结果，不依赖下一次恢复推断。

自定义 ToolPlan 返回错误配对、缺失或重复结果，或进入执行器后 panic，均视为外部效果无法确认：生成关联错误结果，立即关闭当前 Run 的后续准入，保留 Unknown。已开始的并行工作继续收尾，未开始的后续调用不再执行。Unknown 不自动重试，也不能被 `new_context` 覆盖；根工具域及父子实例保留，用户显式 Continue 开启新 Run，先观察原未知记录。

模型请求只有在未取得观察、无未知外部效果、未发生停止/输入失效且符合重试配置时才能重试。收到片段后发生错误，保留已观察的有序思考和文本，但不把未完成签名当作可回传的完整 reasoning；消息以 Aborted 保存，原始流事件留在私有协议记录中，不执行其已观察工具。

途中消息、工具租约、父子继承和停止继续使用现有唯一 RunControl/工具域。交错轮次不重新创建 Agent、不更换工具实例、不重置 max_steps，也不重置取消令牌。

## 协议与存储

同一兼容端点的历史直接携带 SDK 原生消息，保留块顺序、调用 ID、签名和不透明载荷。SQLite Journal 的结算、消息采用和重开走同一个表示。跨端点只对未来请求做已有的规范投影；原始日志不改写，不把不兼容签名伪装成新模型的有效签名。

已验证协议：

- OpenAI Responses：保留 reasoning item 的身份和 encrypted_content、函数调用及关联输出。
- Anthropic Messages：完整保留 thinking/signature，与 tool_use/tool_result 关联；pause_turn 走提供方续传。
- Chat Completions：保留 reasoning_content，组装完整的流式工具参数后调用；同一历史可多次工具往返并在重开后继续。

模型的具体推理参数和可用能力仍由对应协议/模型决定。运行时允许交错不等于给模型新增其不支持的能力，也不强制每轮产生工具或公开推理文本。

官方契约：[OpenAI reasoning](https://developers.openai.com/api/docs/guides/reasoning#keeping-reasoning-items-in-context)、[Claude tool workflows](https://platform.claude.com/docs/en/build-with-claude/thinking-tool-workflows)、[DeepSeek thinking](https://api-docs.deepseek.com/guides/thinking_mode/#tool-calls)。这些是协议依据；本地夹具并不替代所有线上模型的实际验收。

## 表示与模块

- [core/model.rs](../crates/dolores-core/src/agent/model.rs)：不可变模型观察与配对约束。
- [core/tool.rs](../crates/dolores-core/src/agent/tool.rs)：宿主调用、错误/未知结算、panic 边界。
- [core/controller.rs](../crates/dolores-core/src/agent/controller.rs)：唯一上下文写入、调度、预算、停止和输入。
- [infra/model_port/](../crates/dolores-infra/src/agent/model_port/)：装配、request、response、stream、tools 分开；不在一个文件混合所有逻辑。
- [server/projection.rs](../crates/dolores-server/src/api/projection.rs)：按原始内容顺序投影，文本之后的新思考产生新段，不重排到所有正文之前；各段只展示自身引用。

时间线身份是 conversation ID + 内容位置 partIndex；工具段还携带工具调用 ID 以供详情查询。移除含义混杂的 itemSeq 和任意乘 1000 的编号。分页仍以数据库会话记录为单位，不由片段顺序承担游标职责。

流式预览传递有序的 `parts: [{kind: "text"|"reasoning", text}]` 与单调 cursor，替代两条独立的聚合字符串。前端只合并相邻同类片段，保持跨页顺序、重复文本、空白以及过期响应拒绝规则。后端直接匹配类型化缓存事件，不再序列化成任意 JSON 再猜测字段。

## 可验证性质与证明边界

核心性质：

1. `dispatch(call)` 必须来自已完成并保存的模型回合，不能来自 reasoning 或不完整参数。
2. 每个回合内调用身份唯一；每个结算的客户端调用恰有一个对应结果。
3. 下一模型请求只能采用已结算且可靠记录的结果，保留兼容协议的推理历史。
4. 停止、输入失效或确认 Unknown 后不再准入旧计划；已准入工作和必要提交全部结算后才能 Finished。
5. 同一 Run 的交错轮次共用逻辑 Step 预算，安全的传输重试另受 max_retries 约束；未知效果不自动重放，不被 `new_context` 掩盖。
6. 持久化和展示使用原始内容顺序，展示键包含内容位置。

私有字段和校验反序列化使模型观察的角色、调用集合/决策矛盾、重复调用等无效组合无法通过公开构造边界进入内核。仍需假设安全 Rust、SDK 正确解码及宿主端口遵守本地工作收尾契约；不声称任意 Rust 扩展和远端系统都被类型系统证明。

[有限状态模型](experiments/interleaved-reasoning/model.py) 穷举两轮、每轮至多两次调用下的流结束、记录、准入、乱序完成、停止、输入、未知结果和下一轮边界，包含五个删除关键约束的负对照。该模型验证的是有界抽象协议，不是无限状态证明、Rust 源码等价证明、数据库/网络实现证明或活性保证。真实代码由下面测试连接到这些性质。

## 验证入口

```bash
python3 -B docs/experiments/interleaved-reasoning/model.py
cargo test -p dolores-core -p dolores-infra -p dolores-server --lib --tests
cd apps/sidecar
npm test
npm run build
node --test tests/browser.test.mjs
```

协议夹具经过生产 Agent、Rig HTTP/SSE 编解码和 SQLite Journal，验证连续两轮工具调用、无正文的 thinking+工具响应、原生 reasoning 回传、关闭重开、共享预算、截断/流错误、重复调用拒绝及显式继续。内核测试覆盖错误结果配对与未知结果阻止 reset，既有停止/途中消息/父子继承竞态测试继续适用。浏览器夹具验证同一会话记录的多段思考、工具、正文和流式片段的独立身份。

### 构造性论证与本次结果

模型观察不变量可以按公开操作归纳：构造器先检查 assistant 角色、ID 唯一性及决策/调用集合关系；克隆保持值相同；读取方法不修改值；内部工作盖章只能修改记录元数据；反序列化再次经过同一构造器。因此成功构造的观察不会在这些操作下变成“有待执行调用却宣称 Complete/Continue”的矛盾值。调用提取只匹配 SDK ToolCall 变体，推理字符串没有生成调用的路径。该论证依赖代码中这些边界，不能推广到 unsafe 篡改、错误 SDK 或不遵守契约的宿主扩展。

2026-10-29 本地离线验证：381 项后端测试通过（另有 1 项既有网络安装测试忽略），108 项前端单测和 32 项 Playwright 端到端测试通过；Svelte/TypeScript 检查无错误、无警告，前端生产构建与 Sidecar/TUI release 编译检查通过。最终有限模型覆盖 10,672 个状态、13,152 条迁移，五个负对照均有反例。
