# Sidecar / dolores-server 重构

本文是此前服务拆分与桌面修复记录。2026-10-21 开始的整体重构已将原 core 的外部实现和现有产品执行链路迁入 `dolores-infra`；新的 core 与单库内核进度见 [实施记录](dolores-target-implementation.md)。

业务边界迁入 `crates/dolores-server`，该 crate 仅提供 lib。`dolores-core/src/service` 已移除，核心领域类型保存在 `domain`，领域通知保存在 `events`，会话持久化与资源规则保存在 `session`。业务编排、DTO 投影、设置查询和 Axum 接口属于 server。

Sidecar 管理 server 启动与退出，关闭主窗口进入后台不会停止服务。前端业务统一使用 HTTP，WebSocket 只广播标识、事件主题和序列号。服务端先建立广播接收器再发送 ready，客户端随后首次查询；重连、序列缺口和广播积压要求重新同步。查询中收到的失效提示保留到下轮刷新；重连前开始的旧查询不能覆盖新状态，写操作不自动重放。

服务嵌入前端构建产物，同一个监听地址提供页面、HTTP API 和 WebSocket。标题栏服务按钮提供地址气泡、复制、刷新与 Escape 关闭。原生窗口、托盘、快捷键与工作区启动保留在 apps/sidecar。

## 验证

- 后端 23 项、前端 101 项、浏览器 9 项通过；Svelte/TypeScript 检查为 0 错误、0 警告，生产构建成功。
- `cargo test -p dolores-server --offline`：应用服务回归和真实 HTTP/WebSocket 集成测试，覆盖两个客户端广播、订阅 ready、通知无业务内容、HTTP 状态查询、重连及宿主关闭。
- 前端纯逻辑和 transport 测试覆盖首次 ready 前断连、并发事件合并、重连、resync、旧查询重试及写操作单次执行。
- Svelte/TypeScript 检查、生产构建与浏览器回归覆盖会话创建后的项目刷新、手机布局、流式消息、历史分页和地址气泡。

扩大检查时发现下列迁移前已有的 core 测试问题：

- `context::tests::session_log_is_rendered_only_after_set`：断言仍要求旧的 Session log 文本。
- `model::template::tests::openai_effort_options_are_accepted_by_the_pinned_rig_version`：依赖不存在的 openai/gpt-5.6 模板。
- `tools::mcp::manager` 的两个名称测试和 `tools::discovery::tool` 的加载测试：断言要求 mcp__ 前缀，现有实现使用 mcp-。
- `sync::mailbox::tests::close_drains_ready_value_then_returns_error` 与 `send_returns_value_when_closed` 挂起；该模块此次未改动。停止原检查并跳过这两个测试后，core 结果为 209 通过、5 失败。

2026-10-12：宿主 Bazzite/Fedora 44 缺少 GTK/WebKitGTK 开发包，改用现有 `fedora-dev` 开发容器完成 Linux x86_64 release 编译。原生编译修复了嵌入资源文件的路径，以及桌面路径工具的导入与可见性。宿主动态库检查通过，已启动桌面程序；实际进程提供的页面与最新 dist 一致，项目查询 HTTP 200，WebSocket 收到 ready。桌面交互效果仍需实际体验。

构建可执行文件（先在 `apps/sidecar` 执行 `npm run build`，再在仓库根目录执行）：

```bash
distrobox enter fedora-dev -- cargo build -p dolores-sidecar --release --offline --features tauri/custom-protocol
```

输出为 `target/release/dolores`；`tauri/custom-protocol` 启用桌面内嵌页面，运行无需 Vite 开发服务器。

## Linux 悬停绘制修复

在当前 Bazzite/NVIDIA/XWayland 环境中，透明主窗口在鼠标悬停引发局部重绘后会丢失大部分可见内容，仅剩个别控件；前端诊断没有新的异常。关闭 WebKit 加速合成只能恢复初始完整画面，用户确认悬停时仍会消失，因此未保留这项无效的默认设置。

Linux 平台配置改为不透明主窗口，动态创建的独立会话窗口同样使用不透明表面。已重新编译 release 并在没有外部合成环境变量的情况下启动，主窗口为 24-bit TrueColor；用户确认鼠标在界面各处移动后内容不再消失。修复后实际 HTTP 查询及 WebSocket ready 检查通过。Linux 主窗口与会话窗口因此不再透出桌面背景。

随后用户报告气泡悬停后画面也完全透明、点击仍有效。气泡改为不透明 WebView，X11/XWayland 下使用 GTK 原生窗口形状与输入区域裁剪保留圆形，避开 WebKit 的透明表面。相关代码独立放入 `linux_bubble.rs`，仍保留 72px 窗口和居中的 68px 按钮，其他平台不变。release 编译通过，圆形边界/对称性/中心命中/角落排除的 2 项测试通过；实际窗口的原生形状为 `68x68+2+2`，显示为圆形，HTTP 查询返回 200。用户确认悬停、拖拽及点击恢复均正常，气泡不再消失。

## Linux 气泡抗锯齿及残留横线修复

原生窗口形状裁剪是二值区域，虽解决透明 WebKit 绘制故障，但圆周出现锯齿。最终方案改为原生 GTK/Cairo ARGB 绘制：隐藏气泡 WebView，保留其业务状态同步；由原生绘制处理图标、状态点、悬停、拖拽、恢复主窗口及右键菜单。视觉边缘保留分数透明度，输入区域仍限制在圆内。`linux_bubble_render.rs` 独立负责绘制，普通分辨率和高 DPI 下的抗锯齿透明度及状态点颜色均有测试。

窗口显示时 GTK 曾重新显示隐藏的 WebView，额外占用一行像素，使气泡变为 72×73 并产生顶部横线。设置 `no_show_all` 后恢复为 72×72。已重新编译启动，实际窗口为 32-bit ARGB，无二值视觉形状；用户确认外观、悬停、拖拽、右键菜单和点击恢复均正常。最新前端资源与运行中的 HTTP 页面一致，项目查询返回 200。

## 工具详情弹窗可见性修复

工具详情原先挂在虚拟聊天列表的消息节点内。虚拟列表的 `transform: translateY(...)` 使固定定位弹窗以列表内容为包含块，长会话滚动后详情面板偏离窗口并被滚动区域裁切。复用 `portal` 将弹窗挂到 `.sidecar-shell`，保留主题继承和弹窗键盘管理。

新增浏览器回归使用 200 条历史消息和末尾工具记录，确认列表已滚动后，在浅色与深色主题下检查面板完整位于窗口内、结果文本可命中、刷新展示新结果、焦点保持在弹窗内及 Escape 关闭。旧构建在面板边界检查失败；修复后全部 10 项浏览器回归通过，Svelte/TypeScript 检查为 0 错误、0 警告，Linux release 编译成功。

已启动新版，实际服务页面与最新 dist 一致，项目查询成功，WebSocket 收到 ready；用户确认工具详情可以正常显示。

## Markdown 复制交互

移除整条助手消息的右键 `Copy content` 菜单。共享 `MarkdownContent` 根据真实选区显示 `Copy`，在打开菜单时保存选中文字，避免点击菜单或焦点变化改变复制内容。菜单通过 `portal` 挂到应用根层，避免虚拟列表裁切，保留主题，并在点击外部、Escape、滚动和窗口尺寸变化时关闭。普通回复、思考内容和子会话复用同一交互。

助手回复底部复用用户消息的 `CopyMessageButton`，复制完整 Markdown 原文，并提供成功/失败反馈。Svelte/TypeScript 检查为 0 错误、0 警告，生产构建成功；全部 11 项浏览器回归通过，覆盖长会话中的部分选区、菜单可见性、选区快照、未选择时无菜单、底部完整复制、浅色/深色主题、Escape 关闭及用户消息复制。流式阅读回归使用真实滚轮输入，验证用户离开底部时取消跟随。

Linux release 编译完成并已启动新版。实际服务页面与最新 dist 一致，项目查询成功，WebSocket 收到 ready；用户确认选区右键复制及回复底部整条复制均正常。

## Step 悬停范围修复

计划面板的悬停事件绑定在默认铺满整行的 flex 容器上，导致 Step 按钮两侧空白也会展开任务列表。将该容器改为 `w-fit mx-auto`，保持居中并把触发范围收窄到按钮；绝对定位的任务列表仍是其子节点，鼠标移入列表时保持展开。

新增浏览器回归覆盖按钮两侧及整行边缘不触发展开、按钮悬停展开、离开后关闭、移入任务列表保持展开、点击固定与点击外部关闭，以及键盘焦点进入/离开。全部 12 项浏览器回归通过，Svelte/TypeScript 检查为 0 错误、0 警告，生产构建成功。

Linux release 编译完成并已启动新版。实际服务页面与最新 dist 一致，项目查询成功，WebSocket 收到 ready；用户确认 Step 两侧空白、按钮及任务列表的悬停显示和收起均正常。

## Windows 气泡切换及主窗口恢复

用户反馈 Windows release 收起后看不到气泡，托盘 Show 也不能恢复可见主窗口。代码检查发现：旧气泡坐标未按当前显示器工作区校正；切换时先隐藏主窗口，且未确认隐藏创建的气泡 WebView 已完成渲染；恢复逻辑先探测隐藏的主窗口，失败后重新加载，但尚未持久化目标模式，启动恢复可能再次读取 bubble 模式并隐藏主窗口。这些缺陷已修复；用户机器上的实际触发原因和最终显示效果仍待 Windows 验证。

新增 `bubble_window.rs` 统一处理前端、托盘及关闭窗口的气泡切换，按当前显示器工作区及 DPI 校正位置，并串行化模式切换。Windows 显示气泡后通过前端就绪应答检查可见按钮，必要时重载并重试；成功后才隐藏主窗口，失败保留主窗口。Show 先持久化 main 模式、校正主窗口位置并显示，再探测及恢复 WebView，避免重载后再次收起。托盘 Reload 同样先保存 main 模式。

Svelte/TypeScript 检查为 0 错误、0 警告；14 项浏览器回归和 18 项原生测试通过，覆盖气泡就绪应答、恢复命令、切换失败保留主窗口、旧坐标、多屏及高 DPI 定位。Windows x64 release 和 NSIS 安装包已生成；解包验证安装包包含最新可执行文件和前端资源，仅存在预期的 NSIS 类型标记差异。交付副本位于 `target/windows-release/Dolores_0.1.0_x64-bubble-fix-setup.exe` 和 `target/windows-release/Dolores-bubble-fix.exe`。Windows 实机验证待用户完成，测试前需从托盘 Quit 退出旧进程，避免单实例机制继续唤起旧版本。

## 主窗口恢复后宽度累积

主窗口在气泡切换、关闭到托盘及前端自动保存时使用外部尺寸，恢复时却通过 Tauri `set_size` 设置内容区域尺寸。Windows 无标题栏窗口的阴影和不可见边框使外部尺寸大于内部尺寸，导致每轮保存、恢复都再次增加边框占用。

统一保存内部物理尺寸及外部物理位置，窗口数据新增 `sizeKind: "inner"` 标记；缺少标记的旧数据按外部尺寸处理。独立的 `window_bounds.rs` 负责原生采集、旧数据迁移及恢复。恢复先取消最大化并定位目标显示器，再依据该显示器下实际内外尺寸差值转换旧数据，持久化标记后设置内部尺寸，最后校正外部位置并恢复最大化状态。前端启动恢复委托同一原生入口，自动保存改用 `innerSize()` 并带标记。旧配置只转换一次，不会继续累积，也不会推测并撤销过去已经累积的用户窗口尺寸。

Svelte/TypeScript 检查为 0 错误、0 警告，生产构建成功；21 项原生测试及 15 项浏览器回归通过。新增覆盖无标记旧数据、常规/高 DPI/无边框差值、连续 20 次尺寸转换及序列化后数据不变、标记后的数据不因边框变化而重复缩小、异常尺寸保护，以及前端启动恢复和通过桌面桥接模拟 resize 事件的内部尺寸保存。Windows 实机交互仍待用户测试。

Windows x64 release 和 NSIS 安装包已重新生成，解包确认包含最新原生命令、尺寸标记、前端资源及 MiMo/DeepSeek 模型模板。安装包为 `target/windows-release/Dolores_0.1.0_x64-window-size-fix-setup.exe`，独立程序为 `target/windows-release/Dolores-window-size-fix.exe`。Windows 构建现在使用已有 `fedora-dev` 容器中的 LLVM 工具，避免依赖重启后会失效的 `/tmp` 工具路径。
