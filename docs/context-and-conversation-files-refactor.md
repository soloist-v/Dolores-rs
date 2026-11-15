# 上下文与会话文件存储重构方案

日期：2026-10-30。状态：已实施；代码映射和验证范围见第 8 节。

本文定义两个改进：移除有状态的 context 投影及图片隐藏/恢复机制；将会话资源改为磁盘文件，由同一会话 SQLite 中的文件表管理。它更新 [目标架构](dolores-target-architecture.md) 的图片可见性设计，以及 [会话日志方案](conversation-storage-redesign.md) 的 BLOB 资源存储、备份和资源回收设计；其他执行和会话日志规则继续沿用。

2026-10-31 后续设计：[Agent 环境配置与正文资源引用方案](agent-environment-and-inline-resources-redesign.md) 定义带位置的用户输入来源文档、图片/大文本附件和配置锁定。该方案尚未实施；沿用本文的 FileStore、完整模型输入和无状态请求准备，不恢复上下文投影。

## 1. 最终模型

```text
用户输入 / 模型响应 / 工具结果
              ↓
会话提交：完整消息 + 文件引用
              ↓
Journal 提供当前 epoch 已采用的有序上下文快照
              ↓
请求准备：装配指令、读取被引用的文件、生成 SDK 请求
              ↓
SDK 编码并发送给模型
```

唯一的消息来源是 Journal 确认的上下文。当前上下文中的文字、推理、图片、工具调用和反馈完整参与请求；请求准备不按年龄、图片数量或隐藏标志删减内容。`new_context` 通过已记录的上下文切换事实建立新 epoch，旧历史及其文件仍可查询。

目标只需要两个边界：**Journal 决定采用哪些消息；FileStore 保存和读取不可变文件。** 模型适配器装配一次请求，不拥有另一份会话历史，也不引入新的上下文策略管理器。

## 2. 移除 context 投影

当前 `AgentContext` 重复保存 `history`、`prompt` 和 `visible_image_ids`。`AgentModelPort::prepare` 每次把内核快照再灌入其中，图片隐藏又只覆盖普通消息中的图片。新模型直接使用内核快照。

| 当前实现 | 重构动作 |
| --- | --- |
| `AgentContext.history/prompt`、`CompletionInput` | 删除；直接从有序快照构造 `CompletionRequest` |
| `visible_image_ids`、图片占位、`reveal_images`、`reveal_image` 工具 | 删除，包括工具注册、提示词和请求清单中的可见性状态 |
| `Scope.attach_context/context` | 删除供工具修改请求历史的共享入口 |
| 系统提示词、身份、规则、工作目录和运行环境说明 | 提取为普通的指令构造函数，初始化上下文时交给 Journal |
| `view_image`、浏览器截图、桌面截图 | 统一返回真实图片工具结果，不额外追加 synthetic user 图片消息 |
| 请求准备 | 保留必要的附件读取、格式处理和协议校验，不保存跨请求的可变历史 |

请求准备接收一个冻结的上下文快照和模型配置。以最后一条实际消息及其前缀装配 SDK 请求，保留顺序、工具调用配对和 assistant 尾项；不为适配旧 `prompt` 结构补造空 user 消息。

SDK 继续负责 provider 编码与原生块回放校验。现有跨 endpoint 的原生块兼容处理仍属于协议边界，不能与图片隐藏一起删除；不兼容时明确转换或报错，不能丢掉可读内容来假装请求有效。

模型不支持当前上下文中的图片、图片缺失或请求超限时，返回明确错误。错误恢复若需要创建新上下文，也必须产生 Journal 中可追溯的 epoch 切换事实，不能在请求准备中偷偷裁剪或摘要。

`view_image` 支持读取本会话 `file_id` 或导入明确的路径/URL，将图片作为一次新的工具观察返回。这样新 epoch 可以重新查看旧图片，无需恢复历史消息的“可见状态”。

## 3. 文件与数据库

保留一个会话一个 `conversation.db`、一行一条完整消息、按 `seq` 追加、按 `epoch` 区分上下文的结构。

```text
sessions/<session-id>/
  conversation.db
  conversation.runtime.lock
  conversation.files.lock        # 发布、提交、回收与导出的跨进程保护
  files/<id前两位>/<file_id>       # 不可变内容；不依赖原文件名
  files/.staging/                 # 提交前临时文件
  private/                       # 可重建的工具工作文件
  subsessions/<child-id>/         # 子会话独立数据库和 files/
```

`FileId` 直接使用文件字节的 BLAKE3 哈希，延续已有内容寻址身份。相同字节复用一个文件；消息身份和观察时间仍由各自的消息记录表达。文件路径相对于会话目录保存，读取时校验受控目录和规范路径，导入数据不能指定任意宿主路径。

为保持单一资源模型，将现有 `resource_blobs` 的字节承载统一迁入 FileStore：图片、文档、图标以及原来外置的较大文本/JSON/协议载荷共用一个文件目录和索引。普通消息正文及结构继续保存在消息 JSON 中。工具图标的展示属性仍归工具图标表，由该表引用文件。

新增/调整的核心表如下，所有外键均在同一个会话数据库中：

```sql
CREATE TABLE files (
    file_id TEXT PRIMARY KEY CHECK(length(file_id) = 64),
    media_type TEXT NOT NULL,
    byte_length INTEGER NOT NULL CHECK(byte_length >= 0),
    relative_path TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL
);

CREATE TABLE message_file_refs (
    message_id TEXT NOT NULL REFERENCES messages(message_id),
    slot TEXT NOT NULL,
    file_id TEXT NOT NULL REFERENCES files(file_id),
    PRIMARY KEY(message_id, slot)
);

CREATE TABLE file_links (
    owner_file_id TEXT NOT NULL REFERENCES files(file_id),
    dependency_file_id TEXT NOT NULL REFERENCES files(file_id),
    PRIMARY KEY(owner_file_id, dependency_file_id)
);
```

- `files` 保存内容本身的元数据；图片宽高等可按需增加，不存 BLOB 或 Base64。
- `message_file_refs` 是消息内容引用的关系索引。`slot` 精确定位有序内容块，包括嵌套的工具结果；提交时由 codec 生成并校验，与消息 JSON 一致。
- `file_links` 延续现有资源依赖关系，用于请求记录、执行观察等文件对其他文件的引用闭包。其他现有表的资源外键统一指向 `files.file_id`。

文件字节、身份和固有元数据不可覆盖。图片的使用方式（例如 detail）属于消息内容的语义属性；图标的主题、显示尺寸属于展示记录；不把这些属性混成文件的全局可变状态。

## 4. 消息引用与请求加载

存储 codec 升级到 v2，只在已知内容槽位中将图片来源编码为文件引用，例如：

```json
{
  "type": "image",
  "data": { "$file": "<file_id>" },
  "detail": "auto"
}
```

该例是存储表示。消息保留图片部件的位置和必要语义属性；图片字节不进入 `messages.content_json`。编码器同时写入 `message_file_refs`。大文本等已外置内容也通过相同 FileStore 引用恢复，不新增一套图片专用仓库。

加载时分两个用途：

1. 历史查询和前端 DTO 只读取消息结构、文件元数据与带会话身份的资源地址。用户查看图片时，再通过会话文件接口读取字节。
2. 运行时恢复现有 SDK 消息时，可使用指向自有文件的受控 `file://` 来源。模型适配器发送前将这些来源解析为 SDK 支持的实际图片内容；存储引用和本机路径不会直接发给远端模型。core 无需认识 SQLite、文件表或文件系统。

用户上传、粘贴、`view_image`、浏览器/桌面截图、模型返回的图片和 MCP 的标准图片内容均走相同入口。MCP 图片在适配器中转为 typed image，避免把标准图片块再次包进普通 JSON。外部文件和可取得的远程图片在接纳时复制到自有存储，不依赖原路径或 URL 长期有效。

只处理类型明确的内容字段；不递归猜测工具参数或任意 JSON 中的 `data`、`image` 字段。必要的 provider 原生/不透明载荷保持原样，作为文件保存；无法取得字节的 provider 外部引用必须明确保留其外部性质，不能伪造本地文件。

同样检查输入回执、Work 观察、流预览、请求清单、checkpoint 和工具执行证据：已记录的消息使用消息引用，文件使用文件引用，避免通过序列化完整 SDK 请求再次保存图片 Base64。未完成的媒体流可保存为原始片段文件，不能冒充已完成的图片。原始传输诊断若必须保留，则作为独立文件引用保存；通知仅传身份和失效水位。

## 5. 提交、恢复与文件回收

数据库事务与文件写入之间采用“文件先持久化，引用后提交”的顺序：

1. 在会话写入所有权保护下，把字节写入同一文件系统的 staging 文件，计算哈希和元数据，完成文件同步。
2. 发布到按 FileId 确定的最终位置并同步目录。已有相同文件时校验后复用；不覆盖损坏的既有文件来掩盖问题。
3. 在同一 SQLite 事务中登记 `files`，追加消息/执行事实并写入引用及依赖。所有被引用文件必须已就绪。
4. COMMIT 确认后返回成功和发送通知。提交失败可留下未引用文件，不能留下已确认却没有文件的消息。

FileStore 由会话宿主装配；Journal 的提交器拥有准备写入至 COMMIT 结束的文件保护范围。GC 和提交共用该所有权边界，避免删除已写文件但尚未提交引用的内容；导出持有回收屏障。中断后可验证并清理 staging 和未登记文件，不新增可独立漂移的“安装/上传状态机”。

GC 沿现有持久根与 `file_links` 求可达闭包。根包括所有 epoch 的消息、已接纳未采用的输入、未完成工作及其预览、执行证据、请求记录、工具快照和图标。`new_context` 不使旧 epoch 文件失去引用。回收先在受控事务中确认不可达并删除索引，再删除文件，文件删除结束前不释放保护，防止相同 FileId 被重新提交时误删；崩溃留下的孤儿文件可再次清理。

父子会话各自拥有文件目录和文件表。复制上下文或导入父会话消息时，将被引用内容登记到目标会话；跨会话传递使用显式的会话身份，不能留下指向父目录的永久路径。工具实例共享仍由根工具运行时管理。

## 6. 迁移与归档

迁移在排他所有权下离线执行：保留原库备份，将 BLOB 导出为文件，构建新库的文件索引和引用关系，校验成功后再切换。保留已有资源哈希作为 FileId，保留 MessageId、seq、epoch、CallRef、提交关系和原生载荷。已有消息的存储 codec 可只读恢复，新写入统一采用 v2；不保留两套可写存储后端。

旧日志中的 `reveal_image` 调用和结果是历史事实，正常保留；新工具目录不再暴露它。旧请求清单中的图片可见性信息只作为历史诊断，不恢复成运行时开关。

归档由单个 SQLite 文件升级为包含 `conversation.db`、文件及格式清单的包。先取得一致的数据库快照，再按该快照的引用闭包复制文件，期间阻止对应文件被 GC；并发的新提交不进入本次归档。导入在临时目录验证数据库、引用、大小和哈希后发布整个会话目录。单独复制正在使用的数据库文件不构成完整会话备份。

## 7. 实施顺序与验收

| 阶段 | 主要变更 | 完成条件 |
| --- | --- | --- |
| P1 文件存储 | `storage/conversation` 增加 FileStore；调整 schema、codec、资源读取、GC、归档和迁移 | 已有资源全部从统一 FileStore 恢复；提交与恢复无悬空引用 |
| P2 移除投影 | 删除 `context` 中的历史/可见性管理及 Scope 入口；简化 Agent 装配、模型请求准备和图片工具 | 连续请求保留全部当前上下文图片，无占位或 reveal 开关 |
| P3 产品接入 | 更新上传/截图/MCP、资源 HTTP、历史 DTO、导入导出与文档 | UI 可查看图片，模型可看图，重启和迁移后语义一致 |

重点验收：

- 普通图片和工具结果图片连续经过多个模型请求仍完整可见；有序块、推理和调用配对不变，assistant 续传不补造 user。
- `new_context` 按既定切换事实生效；旧消息、旧截图保留，可按 file_id 重新读取。
- 相同字节去重，多消息引用正确；消息及其他类型明确的图片槽位只保存 FileId，图片字节/Base64 不落库，也不依赖外部绝对路径。
- 在文件发布前后、数据库 COMMIT 前后故障，恢复都不产生已确认的缺失文件；GC、导出与并发提交不互相破坏。
- 移动会话目录、导入导出、父子会话复制后文件仍可解析；删除父会话不破坏已复制的子会话附件。
- 图片缺失、损坏、模型能力不支持或请求超限时明确失败；请求中不泄露内部 FileId URI 或本机 file:// 路径。

实施不需要引入新的消息主体模型、`message_parts` 表、图片可见性策略插件或另一份上下文缓存。完整日志、当前上下文和文件存储各有一个明确的所有者。

## 8. 实施记录（2026-10-30）

- 请求链：`context::render_system` 只构造初始指令；`ExecutionAgent` 将指令与初始历史交给 Journal。`AgentModelPort` 从冻结快照直接装配请求；`CompletionInput`、可见性集合、Scope context 入口和 `reveal_image` 已删除。SDK 原生块回放、跨 endpoint 校验和显式 epoch 切换继续保留。
- 附件链：接纳时保留文字及媒体字节；删除旧预处理中的自动文本外置、重复 private 附件复制和虚拟图片消息。`view_image`、桌面截图、浏览器截图和标准 MCP 图片返回 typed image。`view_image(file_id)` 可读取当前会话旧 epoch 的文件。请求发送前加载图片并检查模型能力及内容哈希。
- 持久化：schema v3、`rig.message` codec v2、不可变 `files`、`message_file_refs`、`file_links` 已接入所有原资源表外键。文件按 BLAKE3 去重；原生/不透明载荷作为独立文件保留。非标准 Base64 拼写也保存为文件，保证 SDK 原生块指纹可精确恢复。
- 读取：运行时恢复完整协议信息；界面历史查询只加载可显示内容与附件引用，不加载原生载荷和传输诊断。前端图片、工具详情与图标通过 `/api/sessions/{session}/files/{file_id}` 读取，图片查看复用既有查看器。
- 所有权：Journal 提交、工具执行证据和快照登记均持有文件保护至 COMMIT；GC 保持保护至文件删除结束。回收遍历所有 epoch、输入、工作、请求、图标和依赖闭包，并清理中断后未登记的文件。子会话复制附件后拥有独立文件。
- 迁移与备份：原 v2 库在运行时排他锁下保留完整备份，再将 BLOB 导出、升级消息引用并验证新库后切换；v0 历史迁移继续支持。归档是带格式清单的 ZIP，包含一致的数据库快照及其文件闭包；导入验证后最后发布数据库。原 SQLite 归档可在导入临时目录中转换；单独的 v3 SQLite 文件不视为完整归档。

验证覆盖文件去重、连续多轮看图、三个模型协议、原生块和交错推理回放、`new_context`、迁移与旧库备份、跨目录归档恢复、父子会话文件独立、提交失败、损坏文件拒绝覆盖、GC 与提交保护、请求清单去重，以及用户消息/回复/工具详情中的图片加载和查看。

验证结果：

- `cargo test --offline -p dolores-infra -p dolores-core -p dolores-server --release`：345 项通过，2 项原有忽略项。
- 文件复用持久化顺序收紧后的存储回归：28 项通过，1 项原有忽略项。
- Sidecar：类型检查与生产构建通过；115 项前端单元/HTTP 测试、36 项浏览器测试通过，包含三处图片展示与查看器的回归。
- Linux Sidecar release 编译检查、Windows MSVC 目标的 `cargo xwin check --release` 均通过；Windows 本机运行未在本次验证范围内。

测试使用临时目录与本机 HTTP/SSE fixture；没有迁移或修改正在运行的个人会话数据。当前改动未生成新的平台安装包。
