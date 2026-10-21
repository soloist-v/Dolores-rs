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

## 运行与验证

在 `apps/sidecar` 中执行：

```bash
npm ci
npm run tauri:dev       # 现有桌面后端与 Svelte 前端
npm test               # 纯逻辑、Markdown parser 与 HTTP/WebSocket 测试
npm run build          # Svelte/TypeScript 检查与生产构建
npx playwright install chromium
npm run test:e2e       # 构建后使用 HTTP/WebSocket fixture 做浏览器回归
```

Tauri 开发和打包需要操作系统对应的原生开发依赖。单独运行 `npm run dev` 使用浏览器 transport，需要配套 HTTP 服务；浏览器测试使用 fixture，无需启动 Sidecar 服务。

发布构建统一使用仓库根目录的 `xtask`，构建脚本只负责转发参数：

```bash
cargo xtask build linux                     # release + AppImage
cargo xtask build windows                   # release + NSIS，Linux/macOS 自动使用 cargo-xwin
./scripts/build-linux.sh --no-bundle        # 只生成独立程序，仍然构建并嵌入前端
./scripts/build-linux.sh --container fedora-dev --no-bundle
./scripts/build-win.sh --container fedora-dev --dry-run
```

输出位于 `target/<rust-target>/release/`，安装包在对应 `bundle/` 目录下；程序内嵌桌面页面和 HTTP 服务页面，运行无需开发服务器。Bazzite 等不可变系统可使用具备 GTK/WebKitGTK 开发依赖的 Fedora 开发容器。完整参数、工具链要求及 Android 入口范围见 [xtask 构建说明](../../xtask/README.md)。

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
