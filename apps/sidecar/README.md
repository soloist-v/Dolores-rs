# Dolores Sidecar

Sidecar 使用 **Svelte 5.57.2 + TypeScript + Vite + Tauri 2**。桌面端与浏览器端共用 `dolores-server` 的 HTTP API 和 WebSocket 通知。Server 是 lib，由 Sidecar 启动和关闭。标题栏的服务按钮展示本机与 LAN 地址并支持复制，手机可直接打开 LAN 地址。

## 模块约定

```text
src/
├── main.ts                 # 选择 transport，挂载应用与诊断
├── App.svelte              # 渲染边界、拖拽预览入口
├── api/
│   ├── client.ts           # SidecarTransport、注入与订阅入口
│   ├── operations.ts       # 有请求和返回类型约束的业务 API
│   ├── events.ts           # 共用事件主题
│   ├── contracts/          # 会话、聊天、输入、设置、事件与请求 DTO
│   └── transports/         # HTTP fetch/WebSocket；桌面能力单独 invoke
├── state/
│   ├── appState.svelte.ts  # Svelte runes 状态与派生值
│   ├── controller.ts      # 组装各功能的操作与生命周期
│   ├── notifications.ts   # 事件订阅、重连与可见性恢复
│   └── notificationActions.ts # 合并通知、串行拉取流缓存、刷新数据
├── features/
│   ├── shell/             # 应用壳、导航、弹窗协调、桌面窗口控件
│   ├── sessions/          # 项目分组、会话列表、管理与相关操作
│   ├── chat/              # 虚拟时间线、Markdown、工具与子会话
│   ├── composer/          # 输入区、附件、引用、IME、提交
│   ├── settings/          # 设置页面、表单、自动保存
│   └── shared/            # 跨功能展示组件
├── platform/              # 桌面窗口、文件选择、剪贴板、打开链接
├── lib/                   # DOM、显式依赖 effect、格式化等小工具
└── app/                   # 可独立测试的时间线、刷新、运行状态等纯逻辑
```

组件负责展示和交互，功能目录中的 `actions.ts` 负责业务操作，`lifecycle.ts` 负责该功能的订阅与 effect。跨页面状态由原生 `$state` / `$derived` 管理，通过 controller 传给界面。增加功能时按职责放入对应目录，避免把操作、协议和界面重新集中到应用壳。

业务代码调用 `api`，窗口与托盘等桌面操作调用 `desktopApi`；组件不直接使用 `invoke` 或 `listen`。更换协议时修改 transport 或 API 映射，界面与功能操作继续使用相同的 DTO。

聊天列表使用 `@humanspeak/svelte-virtual-chat`，按稳定消息键管理可变高度、历史 prepend 和自动跟随。Markdown 使用 `svelte-exmarkdown`，搭配 GFM、remark-math 和 rehype-katex；公式经 AST 渲染，保留未闭合流式公式的处理与代码块复制。

## 通知与刷新

数据以 HTTP 查询结果为准。WebSocket 广播轻量通知，`sidecar://data-changed` 触发缓存失效与重新查询；运行态通知也只包含标识，再通过 HTTP 获取状态。连接收到服务端 `ready` 后才开始首次查询。流缓存和时间线通知通过统一的队列处理，防止晚到的流预览覆盖已持久化消息。

首页项目页与 Sessions 页共用刷新控制器，读取当前分组展开状态和搜索条件。会话集合通知会刷新已展开的项目，并失效隐藏项目的缓存；旧请求和旧分页结果不能覆盖新一轮刷新。窗口重新可见或 WebSocket 重连时也会重新查询，补齐离线期间的数据变化。

## 内置 WebView 浏览器工具

Sidecar 给 Agent 提供内置 `browser` 工具，使用 [Tauri WebView](https://docs.rs/tauri/2.11.5/tauri/webview/struct.WebviewWindow.html) 提供按根会话隔离的浏览器窗口，无需安装浏览器扩展或配置 MCP。从手机连接 Sidecar 时，窗口仍在运行 Sidecar 的电脑上，页面快照与工具结果进入同一会话。

网页弹出新窗口的请求会被拒绝；通过 `new_tab` 显式创建的新页面才能进入当前根会话的资源管理。

会话、会话管理及子会话界面右上角提供浏览器按钮。浏览器未启动时为灰色，窗口存在（包括隐藏或最小化）时为蓝色；点击显示已有窗口，没有窗口时打开空白页。右键菜单的 `Close browser` 会销毁整个窗口及其页面，可随时重新打开，工具实例和登录配置仍保留。标题栏关闭按钮只隐藏窗口；窗口始终不占任务栏，最小化后也从会话图标恢复。该入口与 Agent 使用同一个受根会话管理的资源，不会创建第二套浏览器。父、子会话的图标都查询根会话状态；窗口打开或销毁后，server 广播仅包含根会话标识的 `browser` 变更通知，客户端重新查询状态。重连后也重新查询，不依赖轮询。首次点击会加载空闲根 Agent（需要已配置可用模型），不会提交输入或请求模型；手机端点击会唤起电脑上的窗口。

打开页面和读取快照的工具参数示例：

```json
{"operation":{"action":"new_tab","url":"https://example.com","active":true}}
```

```json
{"tabId":"上一步返回的 tabId","operation":{"action":"snapshot","interactive":true}}
```

同一工具支持 `tabs`、`new_tab`、`close_tab`、`activate_tab`、`navigate`、`back`、`forward`、`reload`、`snapshot`、`query`、`read`、`screenshot`、`click`、`fill`、`type`、`press`、`check`、`select`、`hover`、`focus`、`scroll`、`drag`、`wait`、`evaluate` 和 `storage`。页面操作必须显式指定 `tabId`；导航后重新获取快照，旧元素引用会报 `stale_ref`。历史前进/后退返回请求已提交，使用快照或条件等待观察页面变化，不把历史边界误报为导航完成。

每个根会话只有一个原生窗口，最多承载 8 个子 WebView 页面，通过窗口 `Pages` 菜单或 Agent 的 `activate_tab` 切换。Agent 首次打开页面时窗口默认隐藏，`active` 和 `activate_tab` 只选择页面，不会弹出窗口；仅用户点击会话图标才显示窗口。关闭最后一页保留窗口，右键 `Close browser` 才彻底关闭；Windows/Linux 使用该会话的 `browser/` 目录保存 WebView 配置，macOS 使用该路径派生独立的数据存储标识，根会话之间隔离。子 Agent 继承同一个浏览器工具与资源实例，关闭子 Agent 不关闭父级页面。停止一轮任务不会清空浏览器，卸载根 Agent 或退出应用时关闭窗口。退出通过异步请求保持 GUI 事件循环运行，以便窗口关闭得到实际确认。

DOM 脚本和 Rust 语义快照引擎与 Browser MCP 共用。优先通过 `snapshot → query → read` 获取文字信息；图片、Canvas 或布局问题可用 `screenshot` 获取当前视口 PNG，作为图片工具结果直接发送给支持图片输入的模型。后台截图不会弹出窗口，图片复用会话资源表保存；内置截图不支持 `fullPage=true`。完整契约见 [browser observations](../../docs/browser-observations.md)。交互使用 DOM 事件，结果明确标为 `inputMode: dom`；整页截图、PDF、可信系统输入、CDP、网络拦截、上传与跨源 iframe 控制继续使用外部 Browser MCP。HTTP(S) 和 `about:blank` 可以导航，应用协议和文件 URL 被拒绝。浏览器窗口不在应用 capability 范围内，并且自定义应用命令也按窗口身份拒绝；不向远程页面开放 Dolores 的本地命令。

`evaluate` 支持带 `await` 的 JavaScript 表达式并等待 Promise 结果；Promise 拒绝以页面错误返回。`wait` 在 `timeoutMs`（默认 30000，范围 100–120000）内轮询条件。取消或超时后无法确认执行结果时先关闭并确认页面销毁，再返回 `outcome_unknown`；Agent 保存未知结果并结束当前任务，不会自动重放有副作用的操作。用户显式 Continue 可在本地工作收尾后启动下一轮，复用原工具实例并带上未知结果上下文，先查询浏览器状态；单次未知结果不会永久关闭整个会话的工具域。普通条件等待的取消不会关闭页面。

工具适配位于 `crates/dolores-infra/src/tools/browser/`，Tauri 窗口与求值实现在 `src-tauri/src/webview_browser/`。server 通过可选 `BrowserHost` 装配；独立服务未注入宿主时不向模型暴露这个工具。

Linux 原生浏览器集成验证（使用临时配置目录、隔离虚拟显示与本地测试网页）：

```bash
distrobox enter --name fedora-dev --no-tty -- env GDK_BACKEND=x11 LIBGL_ALWAYS_SOFTWARE=1 WEBKIT_DISABLE_COMPOSITING_MODE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 xvfb-run -a cargo run -p dolores-sidecar --example webview_browser_smoke --release --offline
```

该测试覆盖页面打开、快照引用、表单输入/点击、Promise 求值、等待、严格 CSP 页面、导航/重载后的旧引用失效、根会话存储隔离、取消求值后的页面销毁、单窗口内多页、默认隐藏、不占任务栏、标题栏关闭后保留页面、显式关闭时中止未完成求值以及浏览器重新打开。Windows/macOS 的原生窗口行为需要在相应系统另行验证。

输入区使用一个发送/停止按钮：运行中且草稿、附件、引用均为空时显示停止；有可发送内容时显示发送，可向当前任务追加消息；空闲时默认显示发送。停止中或收尾中禁用操作并保留草稿，空输入框按 Enter 不会触发停止。

## 运行与验证

应用图标的原图与生成提示词见 [app-icon.md](app-icon.md)。更换原图后运行
`npm run icons`，同步生成桌面、移动端、标题栏和气泡图标；浏览器扩展构建时复用
相同的图标资源。

在 `apps/sidecar` 中执行：

```bash
npm ci
npm run tauri:dev       # 现有桌面后端与 Svelte 前端
npm test               # 纯逻辑、Markdown parser 与 HTTP/WebSocket 测试
npm run build          # Svelte/TypeScript 检查与生产构建
npx playwright install chromium
npm run test:e2e       # 构建后使用 HTTP/WebSocket fixture 做浏览器回归
```

Tauri 开发和打包需要操作系统对应的原生开发依赖，以及 wasm-pack 和 `wasm32-unknown-unknown`。开发/构建钩子会先准备共享 Browser MCP 原生桥接程序与扩展包。单独运行 `npm run dev` 使用浏览器 transport，需要配套 HTTP 服务；浏览器测试使用 fixture，无需启动 Sidecar 服务。

发布构建统一使用仓库根目录的 `xtask`，构建脚本只负责转发参数：

```bash
cargo xtask build linux                     # release + AppImage
cargo xtask build windows                   # release + NSIS，Linux/macOS 自动使用 cargo-xwin
./scripts/build-linux.sh --no-bundle        # 只生成独立程序，仍然构建并嵌入前端
./scripts/build-linux.sh --container fedora-dev --no-bundle
./scripts/build-win.sh --container fedora-dev --dry-run
```

最终产物位于 `dist/<rust-target>/release/`，安装包在对应 `bundle/` 目录下，编译缓存保留在 `target/`。程序内嵌页面、共享 Browser MCP 原生桥接程序和三个浏览器扩展包，启动时自动准备桥接和 Native Messaging 注册。浏览器扩展自行展示并复制 MCP 配置，不经过安装器。Chrome/Edge CRX 和 Firefox ZIP 同时输出到程序旁，详见 [Browser MCP](../browser-mcp/README.md)。Bazzite 等不可变系统可使用具备 GTK/WebKitGTK 开发依赖的 Fedora 开发容器。完整参数、工具链要求及 Android 入口范围见 [xtask 构建说明](../../xtask/README.md)。

Linux 主窗口和独立会话窗口使用不透明原生表面，避免 WebKitGTK/NVIDIA/XWayland 下鼠标悬停触发局部重绘时内容消失。气泡使用 GTK/Cairo 原生 ARGB 绘制，圆边保留抗锯齿透明度；WebView 保持隐藏，仅通过桌面接口同步运行状态，避免透明 WebKit 页面重绘。原生输入区域限制圆内点击，原生绘制处理悬停、拖拽和菜单；其他平台继续使用 Svelte 气泡。仅禁用 DMA-BUF 或加速合成不足以解决此故障。

## HTTP/Axum 服务

`VITE_API_BASE_URL` 配置浏览器使用的服务地址，默认同源。协议由 [dolores-server](../../crates/dolores-server/README.md) 实现：

- `POST /api/<operation>`：JSON body 与现有 command 的 camelCase 参数一致，响应为对应 DTO 的 JSON；无返回值可以响应 `204`。
- `GET /api/events`：升级为共享 WebSocket，服务端注册广播接收器后发送 `ready`。
- 通知包含类型、序列号、事件主题与资源标识。状态内容通过 `event_state` / `event_states` 获取。
- 最后一个订阅解除时关闭连接；断连后退避重连，重新连接或收到 `resync` 后刷新数据。

例如查询某项目会话：

```http
POST /api/list_sessions
Content-Type: application/json

{"request":{"projectId":"project-id","offset":0,"limit":20,"query":""}}
```

会话集合变化通知示例：

```json
{"type":"changed","seq":12,"topic":"sidecar://data-changed","key":"global:","sessionId":null,"metadata":{"entityKind":"session_list","sessionId":null,"entityId":null}}
```

Sidecar 的构建脚本嵌入前端静态文件，服务同时提供页面和 API。开发启动会先构建静态文件，再启动 Vite；桌面使用 Vite 开发页面，手机使用嵌入服务提供的页面。单独运行浏览器开发页面时，可用 `VITE_API_BASE_URL` 指向已运行 Sidecar 的服务地址。

浏览器不显示窗口拖拽、独立会话窗口或本地工作区打开操作，附件选择使用浏览器文件输入。手机布局使用动态视口高度。关闭主窗口进入后台后，服务和任务继续；退出 Sidecar 进程时关闭服务、WebSocket 与 Agent。

脚本工具使用 `execute_script`，默认内置 Brush，也可选择内嵌 Lua 5.4（标准库、工作目录模块和 JSON 均可直接使用）；Python 3.13、uv 和 Node.js 随包内置；Python 自动使用 workspace/.venv，无需安装或设置默认。PowerShell 仍使用外部默认环境。详见 [脚本执行与运行时](../../docs/script-execution.md)。

## 交错推理

普通回答与交错推理共用一个 Run；只执行完整的结构化工具调用。按协议保留并回传原始推理、签名与不透明载荷，停止/预算/途中消息不改变工具实例或重置任务预算。时间线和流式预览均保留思考、正文、工具的实际顺序，详情见 [统一模型响应与交错推理](../../docs/interleaved-reasoning.md)。


## Agent 配置与正文资源

项目、工作目录和模型统一在输入框上方配置。会话创建后项目与工作目录固定，模型设置通过修订号更新并在下一次模型请求生效。`@` 和 `+` 只插入正文资源；文件、目录、对话、图片与长文本保留插入位置，文件拖入和粘贴复用同一上传与接纳流程。

消息使用 `UserDocument`，资源由 `[[ref:id]]` 绑定；图片与长文本字节保存到会话文件库，历史保留原始文档和文件引用。图片文件引用仍是文字，图片附件才发送真实图片；长文本完整发送。详见 [环境与正文资源协议](../../docs/agent-environment-and-inline-resources-redesign.md)。

## 后台 Agent

标题栏 **Background agents** 按钮汇总所有会话的父子 Agent，徽标显示执行或等待中的数量。列表支持任务摘要、运行状态、搜索、活跃筛选和分页；点击可只读查看完整对话、工具记录、思考与流式正文。向上滚动暂停跟随，点击向下按钮恢复。查看过程不会启动 Agent，也不会改变主聊天草稿。详见 [后台 Agent 管理](../../docs/background-agent-management.md)。
