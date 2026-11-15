# Browser 文字观察与查询

内置 `browser` 与外部 Browser MCP 共享 `dolores-browser` 的观察契约。推荐流程为：

1. `snapshot` 获取紧凑的页面概览。
2. `query` 按文本、角色/名称或 CSS 寻找目标。
3. `read` 阅读目标区域，或用返回的引用执行点击、填写等操作。

优先使用文字结构。关键信息只能通过图片、Canvas 或视觉布局获得时，再使用 `screenshot`。内置 WebView 支持当前视口截图，不提供跨源 iframe 的 DOM 控制。

## 标签与操作目标

内置 `browser` 每个根会话使用一个浏览器窗口，允许多个标签；父子 Agent 共享这些标签。`tabs` 返回 `activeTabId` 和每个标签的 `tabId`、`active`、标题与 URL。用 `new_tab` 新建、`activate_tab` 切换、`close_tab` 关闭。

```json
{"operation":{"action":"new_tab","url":"https://example.com","active":true}}
{"operation":{"action":"tabs"}}
{"operation":{"action":"snapshot"}}
{"tabId":"另一个标签的ID","operation":{"action":"read","locator":"body"}}
{"tabId":"另一个标签的ID","operation":{"action":"activate_tab"}}
{"operation":{"action":"close_tab"}}
```

页面操作省略 `tabId` 时，在执行开始时绑定当前激活标签；执行途中手动切换标签不会转移这次操作的目标。显式指定 ID 可以操作后台标签，不会切换激活页；无效 ID 明确报错，不回退到其他标签。新建标签默认 `active=false`，保持当前选择；第一个标签自动成为激活页。关闭激活页后选择剩余标签，没有页面时返回 `no_active_tab`。激活标签只影响窗口内显示的页面，不会让后台窗口弹出。

普通页面操作结果附带实际 `tabId`；`evaluate` 保持 JavaScript 表达式的原始返回值。外部 Browser MCP 的页面操作仍需显式指定 `connection` 和 `tabId`。

## 定位与等待

所有元素定位参数（`locator`、`scope`、`source`、`destination`）共用以下规则：

- 快照/查询返回的 `@...` 引用。
- CSS 选择器，支持可选的 `css=` 前缀和开放 Shadow DOM。
- `text=Loading...`：合并空白后、不区分大小写的子串匹配。
- `text="Loading..."`：合并空白后、区分大小写的完整文本匹配；双引号内容按 JSON 字符串转义。也支持单引号引用。

文本定位选择最小匹配元素，忽略 script/style 内容，并搜索开放 Shadow DOM。操作时若多个可见元素匹配，返回 `ambiguous_locator`；可用 `query` 的角色、名称或局部范围找到目标，再使用唯一引用。搜索达到 DOM/文本预算时明确报错，不将未搜索部分视为不存在。

```json
{"operation":{"action":"wait","locator":"text=Loading...","state":"hidden","timeoutMs":15000}}
{"timeoutMs":15000,"operation":{"action":"wait","locator":"#results","state":"visible"}}
```

`wait` 要求 `locator` 或 `text`，默认状态为 `visible`。`visible`/`attached` 等待至少一个匹配项可见/存在；`hidden`/`detached` 等待所有匹配项不可见/不存在，匹配项原本不存在时也成功。隐藏副本不会掩盖其他可见匹配项。也可直接使用 `text` 字段，遵循相同状态语义；同时提供 `locator` 与 `text` 时两个条件均需满足。

最外层 `timeoutMs` 适用于整次操作，默认 30000 ms；`wait` 额外接受 `operation.timeoutMs` 并优先使用它。范围均为 100–120000 ms，包含页面准备和轮询时间。条件等待超时返回 `timeout`，保留可用标签；渲染器回调丢失仍按执行层清理规则处理。

## 公共来源与边界

页面脚本采集 DOM 事实，Rust 负责语义解释、引用、查询、输出预算与分页。WebView 原生宿主、浏览器扩展中的 WASM，以及 Firefox BiDi 使用同一个引擎。此结果的来源标记为 `semantic_dom`，不宣称是平台原生可访问性树。

模块位于 `crates/dolores-browser/src/document/`：

- `mod.rs`：文档索引与统一入口。
- `render.rs`：文字与 Markdown 渲染，共用文字块边界。
- `snapshot.rs`：紧凑的文字/JSON 概览。
- `query.rs`：确定性的文本、正则、角色和 CSS 查询。
- `text.rs`：单次文本索引、匹配区间和 DOM 来源定位。
- `read.rs`：正文、Markdown、表格、链接和表单投影。
- `pagination.rs`：输出预算与版本绑定的游标。

页面正文作为读取数据返回，语义理解由调用它的 Agent 完成，工具内部不再次调用模型。

## Snapshot

内置工具示例（外部 MCP 使用同名 `browser_snapshot`，并提供 connection/tabId）：

```json
{"tabId":"...","operation":{"action":"snapshot"}}
```

默认 `format=text`、`compact=true`、`maxNodes=200`、`maxChars=12000`。文字节点包含角色、引用、名称，以及存在时的标题级别、链接地址、值预览、禁用/选中/展开/必填状态。表格和列表在紧凑概览中折叠，输出行数或条目数；通过引用局部阅读，或以 `compact=false` 展开。

```json
{"action":"snapshot","scope":"main","format":"json","compact":false,"maxNodes":100}
```

`scope` 接受 CSS 或已有引用。`interactive=true` 筛选交互元素；`maxDepth` 按保留下来的语义层级限制，避免深层无意义 DOM 包装耗尽深度。`format=json` 返回 `nodes`，文字格式返回 `content`，两种格式均使用相同的引用注册表，不重复输出两份页面。

### 局部增量

对已完整返回的快照，可以用相同参数带上 `since=上次的 revision`。返回 `mode=delta` 时，`changes.added/changed` 为结构化节点（包含顺序位置），`changes.removed` 为已移除的引用；调用方据此更新自己的观察。未变化的快照可返回空变化。

基线不存在、来源/输出不完整、参数不同，或增量不比完整输出小时，返回 `mode=full` 与 `deltaUnavailable`，不可把它当成增量拼接。每个页面引擎最多缓存 8 个完整观察基线；导航、后台重启和淘汰后的首读自然回到完整快照。局部区域更容易得到完整基线，适合在交互后观察表单或结果区域。

## Query

```json
{"action":"query","scope":"main","query":{"by":"text","text":"安装要求"}}
{"action":"query","query":{"by":"text","text":"Python\\s+3\\.[0-9]+","mode":"regex"}}
{"action":"query","query":{"by":"role","role":"button","name":"提交","exact":true}}
{"action":"query","query":{"by":"css","selector":"#content a"},"limit":20}
```

文本匹配支持 `contains`（默认）、`exact`、`regex`，默认不区分大小写，可指定 `caseSensitive=true`。正则采用 Rust regex 的有限复杂度语法，编译大小受限。角色名称的精确匹配通过 `exact=true` 指定。

查询作用于当前区域内采集到的 DOM，不限于最近一次概览展示的节点。文本查询先建立一次带 DOM 来源的规范化文字索引，再把非重叠的匹配区间映射回最小包含节点，避免反复扫描父容器；exact 按节点完整文字边界匹配。每项带 `reference`、`excerpt` 和区域上下文。CSS 支持开放的 Shadow DOM，以及 `host >>> descendant` 显式边界。

查询不负责触发网站自身的搜索。需要站内搜索时，查询搜索框/按钮，再填写并提交。

## Read

```json
{"action":"read","locator":"main","format":"markdown"}
{"action":"read","format":"article"}
{"action":"read","locator":"@e...","format":"table","limit":20}
{"action":"read","locator":"nav","format":"links"}
{"action":"read","locator":"form","format":"form"}
```

`locator` 接受引用或 CSS，默认 `body`。

- `text`：默认，保持正文块的顺序与换行。
- `markdown`：标题、段落、链接、列表与代码等文字投影。
- `article`：优先读取文章区域，其次 main、最后当前区域；排除导航、侧栏和页脚。这是明确的 DOM 规则提取，不是 Mozilla Readability 的完整文章判定算法。
- `table`：读取一个明确的表格或 ARIA grid/treegrid，返回行、单元格引用、文本、表头与 rowspan/colspan。多个表格时先 query 选择，避免任意选中第一个。
- `links`：返回文字与链接地址。
- `form`：返回控件及其当前状态；默认观察不输出密码值。
- `html`、`value`、`attributes`：明确需要底层事实时使用。

字符串按 Unicode 字符分页，`maxChars` 不会拆开 UTF-8 字符；结构化内容按 `limit` 和字符预算分页。单个结构化条目超出预算时返回 `result_too_large`，要求增加预算或缩小区域，不静默删掉半行表格。

## Screenshot

```json
{"tabId":"...","operation":{"action":"screenshot"}}
```

需要额外保存到指定位置时，在工具最外层提供可选 `path`，与 `tabId`、`operation` 同级：

```json
{"operation":{"action":"screenshot"},"path":"screenshots/page.png"}
```

相对路径以当前调用 Agent 的工作区为基准，绝对路径直接使用；自动创建父目录，并以完整 PNG 替换已有文件。导出采用同目录临时文件完成写入后再替换，避免留下半张图片。保存成功的 JSON 元信息包含实际绝对 `path`，图片内容仍返回模型，同时照常保存到会话文件存储。省略 `path` 保持原有行为。`path` 仅用于截图；空路径、保存失败或目标是目录会明确报错。

内置浏览器使用 Linux WebKitGTK、Windows WebView2、macOS WKWebView 的原生页面截图接口，返回当前标签页视口的 PNG，包括图片、Canvas 和 CSS 渲染。截图针对页面表面，不依赖操作系统桌面截屏。后台窗口不因截图而弹出，未激活的标签页也使用明确的 `tabId` 定位。

结果由页面 URL、文档 ID、像素宽高等 JSON 元信息及独立的图片内容组成。图片直接附在对应的工具结果中，下一次模型请求会收到实际图像；base64 不会作为正文交给模型。会话存储复用资源表保存图片，重新加载对话时可恢复原始图像。工具详情的文字视图显示元信息和 `[image]` 占位。

截图要求当前模型配置启用图片输入能力。运行时按本次操作检查冻结的模型能力：纯文本模型仍可使用 snapshot/query/read，但截图在启动原生工作前就被拒绝，并提示切换模型或改用文字操作。

当前内置截图仅支持视口，`fullPage=true` 明确返回 unsupported；需要其他区域时可先滚动再截图。限制为 1600 万像素、8 MiB PNG。捕获期间导航会使结果失效；取消或超时会完成页面清理后再释放调用，不留下后台截图工作。已经完成的原生截图错误不会关闭可用页面。

原生接口参考：[WebKitGTK snapshot](https://webkitgtk.org/reference/webkit2gtk/stable/method.WebView.get_snapshot.html)、[WebView2 CapturePreview](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2#capturepreview)、[WKWebView takeSnapshot](https://developer.apple.com/documentation/webkit/wkwebview/takesnapshot(with:completionhandler:))。

## 来源、截断与引用

观察结果包含 `url`、`title`、`documentId`、`revision`、`source`、`scope`、`sourceTruncated`，以及 `total`、`truncated`、`nextCursor`。

- `sourceTruncated` 表示 DOM 采集已达到节点或体积上限。此时查询零条不代表全页没有目标，`total` 只描述已采集来源。
- `truncated` 表示本次返回尚有后续内容。保持操作参数不变，带上 `cursor=nextCursor` 继续读取。
- 游标绑定文档、采集内容和操作参数，改变内容、页面、范围或查询条件后返回 `stale_cursor`，需去掉 cursor 重新读取。
- 元素引用绑定原 DOM 节点。节点存活时普通更新和局部观察保留引用；导航、替换、页面引擎淘汰或重启后，旧引用明确失效，不按相同文字猜测新目标。
- 观察覆盖当前挂载的 DOM。虚拟列表、未加载分页内容需要通过滚动/点击/等待加载后再读取，`total` 不是网站后端记录总数。

## 验证

共用 HTML fixture：`crates/dolores-browser/tests/fixtures/observations.html`。测试覆盖查询概览之外的节点、局部观察后的引用、中文/emoji 无损续读、游标过期、表头与合并单元格元数据、可操作查询结果、Shadow DOM、隐藏内容和密码值。

`apps/browser-mcp/tests/dom-port.test.mjs` 使用实际 WASM 与 Chromium 验证文本定位、引号转义、多个隐藏/可见副本、动态文本、Shadow DOM、歧义与旧引用。原生 WebView smoke 还验证激活页默认目标、后台操作不切换、关闭后选择、无效 ID，以及条件超时后继续操作原标签。

驱动验证包括真实 Chromium 扩展 + Native Messaging + Rust MCP、Firefox 扩展与 BiDi，以及 Sidecar 的 `webview_browser_smoke` 示例。Rust 单元测试与 WASM 后台注册表测试验证相同的语义和引用边界。

截图回归验证从未显示的后台窗口及未激活标签页，检查 PNG 中真实的 CSS 和 Canvas 像素。Agent 的模拟 HTTP 测试验证 Responses、Chat Completions、Anthropic 请求中存在真正的图片输入，并验证图片经会话资源表存储后的恢复。Windows 交叉编译检查不等同于 Windows/macOS 的真机截图验证。

参考设计：[agent-browser snapshots](https://agent-browser.dev/snapshots)、[Playwright MCP](https://github.com/microsoft/playwright-mcp)、[Mozilla Readability](https://github.com/mozilla/readability)、[Stagehand extract](https://docs.stagehand.dev/v4/basics/extract)。
