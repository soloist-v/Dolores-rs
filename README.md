# Dolores

Dolores 是一个以本地工作区为中心的桌面 Agent。它把模型、工具、持久化会话、MCP 扩展和桌面交互组织在同一个运行时中，并通过常驻 Sidecar 窗口提供多会话工作界面。

本文档面向第一次接触项目的开发者。先读完“架构总览”和“一次请求如何运行”，就能建立项目的核心心智模型。

整体重构进行中：[目标架构](docs/dolores-target-architecture.md) 定义整体边界，[Agent 执行方案](docs/agent-runtime-redesign.md) 记录当前内核契约与实施情况，[实施记录](docs/dolores-target-implementation.md) 保留历史批次。最新的 [会话存储方案](docs/conversation-storage-redesign.md) 明确保留每会话一个 SQLite、消息按时序追加并用 epoch 区分上下文，工具展示信息独立保存；该存储方案已落地，包含引用式 Journal、持久预览、冻结工具展示、迁移与自包含导入导出；原 DataSpace 单库原型已删除。

## 60 秒理解项目

- 当前可用产品是 `apps/sidecar`，技术栈为 Svelte 5.57.2 + TypeScript + Tauri 2 + Rust。
- `crates/dolores-core` 保存通用 AgentRuntime、Run 生命周期、工具域身份和宿主端口；模型适配、SQL、MCP 与本地工具位于 `crates/dolores-infra`。
- Svelte 不直接访问数据库或 Agent，业务通过 HTTP 调用 `dolores-server`；Tauri commands 处理桌面能力。
- `AgentManager` 管理会话宿主，通用 AgentRuntime 串行推进上下文；输入可在任务运行中提交，并获得持久接收回执。
- 模型预览先写入会话 SQLite 再通知 UI；完整消息按时序追加，工作观察与上下文采用使用引用提交。
- 持久化业务数据以 SQLite 为事实来源；通知用于刷新提示和瞬时运行状态。
- 内置工具直接注册；MCP 工具默认延迟加载，由 Agent 使用 `mcp` 按需发现和启用。
- 主窗口、72px bubble 和托盘共同组成桌面生命周期。关闭主窗口只隐藏到托盘，只有托盘菜单中的 `Quit` 真正退出。

## 核心功能

| 能力 | 当前机制 |
| --- | --- |
| 多会话 Agent | 每个会话独立保存工作区、模型、状态、对话和子会话 |
| 项目与工作区 | 支持用户提供的外部目录，也支持 Dolores 创建并管理的工作区 |
| 多模型供应商 | 支持 OpenAI Responses、OpenAI Chat Completions 和 Anthropic Messages 协议 |
| 流式响应 | Rust 侧缓存文本和 reasoning 增量，事件通知 Svelte 增量拉取 |
| 工具调用 | 文件、搜索、Shell、持久终端、电脑控制、Web 搜索、计划、用户确认等 |
| MCP 扩展 | 支持 stdio、Streamable HTTP 和内嵌 command server |
| 子 Agent | 主 Agent 可创建隔离子会话处理独立任务，结果回到父会话 |
| 上下文恢复 | 支持通过 `new_context` 主动切换上下文；模型上下文故障时可由只读 recovery Agent 重建任务状态 |
| 桌面常驻 | 主窗口与 bubble 默认置顶，托盘负责显示、收起、重载和退出 |
| 本地持久化 | 全局数据和每个会话的对话数据分别存入 SQLite |

## 架构总览

```mermaid
flowchart TB
    User["用户"] --> UI["Svelte Sidecar\nSidecarApp.svelte"]
    UI -->|"HTTP"| Core["Axum + 应用服务\ndolores-server"]
    UI -->|"桌面能力 invoke"| IPC["Tauri Desktop Adapter\ncommands.rs"]
    Phone["手机浏览器"] -->|"HTTP"| Core

    Core --> Sessions["Session / Project Service"]
    Core --> Manager["AgentManager\nactor + mailbox"]
    Core --> GlobalDB["全局 SQLite\ndata.db"]

    Manager --> Agent["AutonomousAgent"]
    Agent --> Exec["ExecutionAgent\n模型-工具循环"]
    Exec --> Model["模型 Provider\nRig"]
    Exec --> Registry["ToolRegistry"]
    Registry --> Builtins["内置工具"]
    Registry --> Discovery["mcp"]
    Discovery --> MCP["MCP Runtime"]
    Exec --> SessionDB["会话 SQLite\nconversation.db"]
    Exec --> Preview["持久流式预览\npreview_chunks"]

    SessionDB --> Notify["ServiceNotification"]
    Preview --> SessionDB
    Notify --> Core
    Core -->|"WebSocket 广播刷新提示"| UI
    Core -->|"WebSocket 广播刷新提示"| Phone

    Window["Tauri Window / Tray\nmain + bubble"] --> UI
```

### 分层职责

#### 1. Svelte renderer

入口是 [`apps/sidecar/src/main.ts`](apps/sidecar/src/main.ts)，应用壳位于 [`apps/sidecar/src/features/shell/SidecarApp.svelte`](apps/sidecar/src/features/shell/SidecarApp.svelte)；业务界面按会话、聊天、输入和设置拆分到 `src/features/`。模块约定见 [Sidecar 开发说明](apps/sidecar/README.md)。

Renderer 负责：

- 会话、项目、时间线、设置和 Agent 状态的展示；
- 虚拟列表、分页、流式预览和本地交互状态；
- 通过独立 API 模块调用业务操作，桌面与 Web 共用 HTTP transport；
- 监听 `sidecar://...` 事件，并根据通知重新查询最新数据。

Renderer 不负责：

- 直接读写 SQLite；
- 创建或持有 Agent；
- 直接连接模型或 MCP；
- 把事件 payload 当成完整业务状态。

#### 2. Tauri adapter

[`apps/sidecar/src-tauri/src/commands.rs`](apps/sidecar/src-tauri/src/commands.rs) 是桌面前端与核心之间的适配层。这里仅保留窗口状态与工作区打开等桌面专属操作，业务 DTO 和查询聚合位于 `dolores-server/src/api`。

Sidecar 在启动时创建嵌入式 server。关闭主窗口进入后台时继续服务；退出进程时关闭服务与 Agent。业务运行时会缓存 `CoreService`，data home 修改时停止旧实例并针对新目录重建。

[`apps/sidecar/src-tauri/src/lib.rs`](apps/sidecar/src-tauri/src/lib.rs) 负责应用生命周期，包括：

- 注册 commands 和插件；
- 主窗口、bubble、独立会话窗口和拖拽预览；
- 托盘及 Linux StatusNotifier fallback；
- 窗口位置、大小和显示模式恢复；
- 单实例、关闭到托盘、始终置顶和主窗口健康恢复。

#### 3. dolores-server 应用服务

[`crates/dolores-server/src/application`](crates/dolores-server/src/application) 是 UI 面向核心业务的唯一公共边界。它提供会话、项目、时间线、规则、模型、MCP、计划和用户确认等查询或命令。

先使业务状态可查询，再广播轻量通知。运行态和错误内容同样通过 HTTP 查询，不随 WebSocket 通知发送。前端等待广播订阅 `ready` 后再首次加载，重连和积压时重新同步。UI 收到持久化数据的变化通知后重新读取事实来源，因此可以容忍事件合并、延迟或偶发丢失。

### 核心设计原则

| 原则 | 在代码中的体现 |
| --- | --- |
| 单一业务入口 | UI 通过 HTTP 调用 server 应用服务，Tauri 保留桌面能力 |
| 查询事实、事件失效 | SQLite 保存持久化事实；WebSocket 通知告诉 UI 何时重新查询；瞬时状态通过 HTTP 获取 |
| 会话隔离 | 每个会话拥有独立的消息库、私有目录、进程状态和子会话目录 |
| 串行控制、并行执行 | Agent 控制消息经 mailbox 串行处理；互不冲突的普通工具调用可批量并发 |
| 渐进式工具暴露 | MCP 工具按需发现，避免把全部远端 schema 一次性塞入模型上下文 |
| 可恢复上下文 | reset 前保留锚点，恢复 Agent 只读重建摘要，失败时使用 SQLite 回退 |

#### 4. Agent runtime

执行内核位于 [`crates/dolores-core/src/agent`](crates/dolores-core/src/agent)，通过宿主端口接入模型、工具域、输入和 Journal。产品装配位于 [`crates/dolores-infra/src/agent`](crates/dolores-infra/src/agent)：

- `AgentManager`：保存活动会话宿主与可复制的 Agent handle。
- `AutonomousAgent`：包装执行器、输入准备、模型热切换和上下文恢复。
- `ExecutionAgent`：装配模型、输入、工具与持久化端口；通用内核负责多轮控制。
- `AgentRecovery`：上下文错误时运行只读恢复 Agent；若恢复 Agent 不可用，则从 SQLite 中提取最近锚点作为降级方案。

#### 5. Tool runtime

[`crates/dolores-infra/src/tools`](crates/dolores-infra/src/tools) 中的工具统一由 `Tool` 描述；客户端工具实现 `ToolExecutor`，provider 内置工具使用声明绑定。工具需要声明稳定名称、JSON Schema、来源、模型能力要求、执行模式和副作用信息。

每个 Agent 的 `Scope` 持有实时 `ToolView`，父子共享工具实例：

- 每次模型请求只暴露当前可用且与模型能力兼容的 schema；
- 收到工具调用后，会检查该工具是否确实存在于本次请求的 schema 快照中；
- 普通调用按模型配置的上限分批并发；
- `Barrier` 工具单独执行，保证它与前后调用不重叠；
- registry 锁只做短时同步读取，不跨越 `.await`。

## 一次请求如何运行

```mermaid
sequenceDiagram
    participant U as 用户
    participant R as Svelte
    participant T as Tauri command
    participant C as CoreService
    participant A as Agent actor
    participant M as 模型
    participant X as ToolRegistry
    participant D as SQLite

    U->>R: 发送消息
    R->>T: invoke(send_user_input)
    T->>C: create_session 或 send_input
    C->>A: 投递 AgentRunRequest
    C-->>T: 返回会话快照
    T-->>R: UI 立即进入 running 状态

    A->>D: 记录用户消息
    loop 直到模型给出最终回答或运行终止
        A->>M: 历史 + 当前工具 schema
        M-->>A: 流式文本/reasoning/工具调用
        A-->>R: 通知流缓存变化
        R->>T: 拉取 stream preview delta
        A->>D: 记录完整 assistant message
        A->>X: 校验并执行工具调用
        X-->>A: 工具结果
        A->>D: 记录工具结果
    end
    D-->>R: 数据变化通知后重新查询时间线
```

关键细节：

1. `send_user_input` 不等待整个 Agent 完成，它只负责创建或唤醒会话并投递输入。
2. 流式预览先持久保存于会话 SQLite，再广播变化；Svelte 使用绑定 Work/数据库代次的游标拉取增量，结算后替换为正式消息。
3. 最终 assistant message 和每个 tool result 都进入 `conversation.db`。
4. 持久化消息到达后，UI 用真实时间线项替换临时的 streaming 项。
5. `interrupt` 取消当前 run，但保留 Agent；`stop` 取消并卸载 Agent，下次输入会按最新配置重建。

## 会话、项目与 Agent

### 会话和工作区

创建会话时有两种工作区来源：

- `External`：用户选择已有目录，Dolores 不拥有该目录。
- `Managed`：未指定目录时，由 Dolores 在 data home 的 `workspaces/` 下创建。

删除会话时，只有用户明确要求且工作区是 `Managed`，核心层才会删除工作区。外部目录不会随会话删除。

项目用于给会话绑定稳定的根目录和分组信息。默认项目没有固定根目录；自定义项目必须指向已存在的目录。

### Agent 类型

| 类型 | 用途 | 工具范围 |
| --- | --- | --- |
| `Main` | 用户直接交互的主会话 | 完整基础工具、子 Agent、终端、MCP 等 |
| `Sub` | 主 Agent 委派的隔离子任务 | 基础工具和扩展工具，不再递归提供子 Agent 工具 |
| `Recovery` | 重建中断或超限后的任务状态 | 只读调查工具为主，不执行原任务 |

所有活动 Agent 都由 `AgentManager` 持有。数据库中的 session 表示持久化身份，manager 中的 handle 表示当前进程内是否正在运行，两者不是同一概念。

### 上下文生命周期

对话按 `epoch` 分段。正常运行会持续追加到当前 epoch；`new_context` 或 recovery 会创建新 epoch，并把摘要作为新的输入继续运行。这样既保留完整历史，又避免每次模型请求都携带无限增长的上下文。

## 工具与扩展机制

### 内置工具

基础工具包括文件读取、写入、补丁、搜索、Shell 和路径操作。主 Agent 还可获得：

- 持久 PTY 终端；
- 电脑输入与屏幕相关能力；
- Web 搜索；
- 对话历史搜索；
- 子 Agent；
- `request_user_input`；
- `update_plan`；
- 达到上下文阈值后启用的 `new_context`。

持久终端由 [`crates/pfs`](crates/pfs) 提供。它是一个独立的嵌套 Rust workspace，负责 PTY/ConPTY、增量输出、等待、输入、resize 和进程生命周期。

### MCP

MCP 是 Dolores 唯一的外部工具扩展运行时，支持三种 server 形式：

- `stdio`：连接本地 MCP 子进程；
- `streamable_http`：连接远程 Streamable HTTP server；
- `command`：把声明式命令包装成进程内 MCP server。

Agent 创建时不会连接所有已安装 MCP server，也不会把全部工具 schema 放进 prompt。初始 registry 中，MCP 相关部分只包含 `mcp` 和 MCP resource 工具；内置工具仍直接注册。Agent 可以查询已保存和临时服务，按需加载工具，也可以临时注册新的 MCP 配置、实际调用验证，再用 `persist` 显式保存。动态加载只影响当前 Agent，新建子 Agent 继承同一工具实例。详见 [Agent MCP 管理](docs/mcp-management.md)。

这个延迟发现设计解决两个问题：

- MCP 数量增加时，Agent 启动延迟不会线性增长；
- 未使用的工具不会占用每次模型请求的上下文。

MCP server 的启用状态、会话授权和 Agent 类型会在读取凭据或启动进程之前过滤；include/exclude 规则在 `tools/list` 之后限制最终暴露的远端工具。

### 添加一个内置工具

1. 在 `crates/dolores-infra/src/tools/` 下实现 `ToolExecutor` 并构造 `Tool`。
2. 在 `ToolSet` 中明确该工具属于 `Main`、`Sub` 还是 `Recovery`。
3. 准确声明 schema、模型能力、执行模式、副作用和取消行为。
4. 为 handler 合约、错误路径和调度行为添加测试。
5. 如果 UI 需要专属展示，再扩展服务端 DTO 和 Svelte renderer。

## 数据与持久化

默认 data home 是 `<dolores-executable>/data`，可以在 Desktop Settings 中修改。桌面设置本身保存在可执行文件旁的 `desktop-settings.json`。

```text
<exe-dir>/
├── desktop-settings.json       # data home、窗口状态、分页、打开方式等
└── data/                       # 默认 data home
    ├── data.db                 # 全局元数据
    ├── config.toml             # Main/Sub/Recovery 默认模型 ID
    ├── config.yaml             # Sidecar 高级设置编辑面
    ├── logs/
    ├── mcp-servers/<id>/       # MCP manifest、脚本和资源
    ├── workspaces/<uuid>/      # Dolores 管理的工作区
    └── sessions/<session-id>/
        ├── conversation.db     # 不可变消息、epoch、工作、快照、资源与 outbox
        ├── private/            # 工作文件与可重建的执行产物
        ├── processes/          # 持久终端运行数据
        └── subsessions/        # 子 Agent / recovery 会话
```

`data.db` 保存 session、project、provider、model、rule、MCP 注册与凭据等全局数据。`conversation.db` 是单个会话的事实来源，避免所有高频消息写入同一个数据库。

会话库的创建、只读打开和迁移分开。启动维护对旧会话先备份，再在临时 SQLite 中转换、校验和切换；历史读取不执行迁移。当前 schema、codec 与迁移代码位于 `crates/dolores-infra/src/storage/conversation/`。

安全提示：data home 中包含模型密钥、MCP 凭据、对话和工具产物，不应提交到 Git 或作为普通构建产物分发。

## 桌面窗口机制

Tauri 配置声明三个初始窗口：

| 窗口 | 作用 |
| --- | --- |
| `main` | 480x900 的主 Sidecar，可调整大小，默认置顶 |
| `bubble` | 固定 72x72 的收起状态，默认置顶且不显示在任务栏 |
| `session-drag-preview` | 拖出独立会话窗口时的无焦点预览 |

主窗口和 bubble 的位置、主窗口大小及最大化状态会合并写入 `desktop-settings.json`。关闭主窗口会隐藏到系统托盘；托盘菜单提供 `Show`、`Collapse to bubble`、`Reload main window` 和 `Quit`。

Linux 下若同时存在 Wayland 和 XWayland，Dolores 默认使用 X11 backend，因为 Wayland 协议不允许客户端可靠恢复顶层窗口的绝对坐标。可设置下面的环境变量强制使用 Wayland，但窗口位置恢复会受到 compositor 限制：

```bash
DOLORES_LINUX_BACKEND=wayland npm run tauri:dev
```

Linux 启动时默认关闭 WebKitGTK 的 DMA-BUF renderer，规避部分 NVIDIA/Wayland 组合在透明窗口上创建 GBM buffer 失败并显示黑屏的问题。排查特定驱动时可以设置 `DOLORES_WEBKIT_DMABUF=1` 强制保留硬件路径。

由 `tauri:dev` 产生的 `target/debug/dolores` 是开发运行时，通常会访问 `http://127.0.0.1:1460`，不能代替完整的 `tauri:dev` 启动流程。开发时使用 `npm run tauri:dev`；需要脱离 Vite 独立运行时，先执行 `npm run tauri:build`，再运行生成的 release 二进制或安装包。

Linux 托盘优先使用 AppIndicator；系统没有相关动态库时，应用会通过 D-Bus StatusNotifierItem 和 `com.canonical.dbusmenu` 提供 fallback。

## 仓库结构

```text
Dolores/
├── apps/
│   ├── sidecar/                # 当前桌面产品
│   │   ├── src/                # Svelte renderer
│   │   └── src-tauri/          # Tauri host、commands、窗口与托盘
│   ├── tui/                    # 当前仅有占位入口
│   └── vscode/                 # 预留的 VS Code 前端
├── crates/
│   ├── dolores-core/           # Agent 内核、Run 与宿主端口
│   ├── dolores-infra/          # 每会话 SQLite、模型与工具宿主实现
│   ├── dolores-server/         # Axum 服务 lib、应用编排、API 和 WebSocket
│   ├── pfs/                    # PTY/ConPTY 持久终端嵌套 workspace
│   ├── computer-control/       # 电脑控制聚合层
│   ├── input-control/          # 键盘和鼠标输入
│   ├── screen-capture/         # 屏幕捕获
│   ├── fnm/                    # 独立 fnm 代码，应用不再依赖
│   ├── websearch/              # Web 搜索实现
│   ├── template-render/        # 配置和命令模板渲染
│   └── ...                     # 其他支撑或实验性 crate
├── docs/                       # 设计记录与已实现方案说明
└── Cargo.toml                  # Rust workspace
```

注意：根 workspace 的 `default-members` 仍是 `apps/tui`，但该 crate 当前 `main` 为空。运行实际产品应进入 `apps/sidecar` 使用 Tauri 命令。

## 快速开始

### 前置环境

- Rust stable，项目使用 edition 2024；
- Node.js 22 或兼容版本；
- npm；
- Tauri 2 对应的平台构建依赖；
- Windows 需要 WebView2；Linux 需要 WebKitGTK、GTK 及常规桌面构建依赖。

Fedora 44 可以直接安装完整的 Linux 构建环境：

```bash
sudo dnf install -y \
  gcc gcc-c++ pkgconf-pkg-config \
  nodejs22 nodejs22-npm \
  webkit2gtk4.1 webkit2gtk4.1-devel \
  javascriptcoregtk4.1-devel gtk3-devel libsoup3-devel \
  libayatana-appindicator-gtk3 libayatana-appindicator-gtk3-devel
```

`target/debug/dolores` 是开发配置二进制，仍然依赖同时运行的 Vite（`127.0.0.1:1460`），不能在没有前端服务时单独启动。完整的开发启动和独立运行方式如下：

### 启动桌面应用

```bash
cd apps/sidecar
npm ci
npm run tauri:dev
```

Vite 开发地址固定为 `http://127.0.0.1:1460`，Tauri 会自动打开原生窗口。

首次运行后，在 Settings 的 Models 页面完成以下配置：

1. 选择供应商模板或手动添加 provider；
2. 填写 base URL 和 API key；
3. 添加实际模型 ID；
4. 设置默认模型，或分别指定 Main、Recovery 和 Subagent 模型。

没有任何可用模型时，Agent 会话无法创建。

### 构建安装包

```bash
# 在仓库根目录执行
cargo xtask build linux
cargo xtask build windows

# 或使用 Bash 脚本；缺少原生依赖时可指定已有的开发容器
./scripts/build-linux.sh --container fedora-dev
./scripts/build-win.sh --container fedora-dev
```

默认生成 release 程序及 Linux AppImage / Windows NSIS 安装包，最终产物收集到 `dist/<rust-target>/release/` 及其 `bundle/` 目录下，编译缓存保留在 `target/`。`--no-bundle` 仅构建独立程序，`--bundles deb,rpm` 可选择 Linux 包格式，`--dry-run` 打印构建计划。Android 目前只提供构建入口，应用适配另做。参数和前置依赖见 [xtask 构建说明](xtask/README.md)。

### 常用验证命令

```bash
# Rust 格式和核心测试
cargo fmt --all -- --check
cargo test -p dolores-core -p dolores-infra -p dolores-server
cargo test -p dolores-sidecar --lib

# Sidecar 前端测试和生产构建
npm test --prefix apps/sidecar
npm run build --prefix apps/sidecar

# 较完整的 workspace 检查
cargo check --workspace --all-targets
git diff --check
```

## 修改代码时的边界

- UI 行为只改 Svelte；涉及业务事实时先建立服务端命令/查询，再接 HTTP API。
- 不要让 Svelte 读取数据库文件，也不要把 Tauri DTO 泄漏进 `dolores-core`。
- 新架构的持久状态经 typed commit 写入同一 `data.sqlite3`；既有 `data.db` / `conversation.db` 保留到显式导入切换，不跨运行时双写。
- 持久化业务数据由 SQLite 提供，WebSocket 只广播轻量失效提示，客户端按通知查询内容。
- 新外部工具统一走 MCP；不要创建另一套平行扩展协议。
- 工具执行必须支持取消边界，且不能持有 registry 锁跨越异步等待。
- 改动窗口显示逻辑时，要同时验证 main、bubble、托盘、关闭、恢复和多显示器位置。

## 推荐阅读顺序

1. [`apps/sidecar/src-tauri/src/commands.rs`](apps/sidecar/src-tauri/src/commands.rs)：理解前端如何进入核心。
2. [`crates/dolores-server/src/application/session.rs`](crates/dolores-server/src/application/session.rs)：理解会话创建、唤醒和输入投递。
3. [`crates/dolores-core/src/agent/runtime.rs`](crates/dolores-core/src/agent/runtime.rs)：理解执行控制与所有权；[`SQLite Journal`](crates/dolores-infra/src/agent/journal.rs) 实现当前会话持久化适配。
4. [`crates/dolores-infra/src/agent/execution.rs`](crates/dolores-infra/src/agent/execution.rs)：理解模型与工具循环。
5. [`crates/dolores-infra/src/tools/toolset/mod.rs`](crates/dolores-infra/src/tools/toolset/mod.rs)：理解不同 Agent 获得哪些工具。
6. [`crates/dolores-infra/src/storage/data_home.rs`](crates/dolores-infra/src/storage/data_home.rs)：理解数据目录和数据库边界。
7. [`apps/sidecar/src-tauri/src/lib.rs`](apps/sidecar/src-tauri/src/lib.rs)：理解窗口、bubble 和托盘。
8. [`docs/conversation-storage-redesign.md`](docs/conversation-storage-redesign.md)：理解每会话 SQLite、时序消息、epoch 与独立工具展示的重构目标。

`docs/` 中的文件主要是设计与实现记录。阅读时先看各文档顶部的状态；当计划文档与代码不一致时，以当前代码和本 README 的“当前机制”为准。
