# 内置运行时与 workspace Python

Dolores 的桌面发布包包含完整 Python 3.13、uv/uvx 和 Node.js/npm/npx。
它们属于应用资源，不登记为数据库安装结果，也不需要选择默认环境。
Node.js 在在线构建时检查最新稳定版；Python 固定为 3.13 系列，使用构建 uv
支持的具体补丁版本。每次发布的实际版本、目标平台、来源和文件校验值保存在清单中。

## 构建与发布

```bash
# 只准备运行时；构建主机须有 uv，不修改用户的 Python/Node 安装
cargo xtask runtimes --target x86_64-unknown-linux-gnu
cargo xtask runtimes --target x86_64-pc-windows-msvc
# 强制更新 uv/Python 和 Node 的发布资源
cargo xtask runtimes --target x86_64-unknown-linux-gnu --refresh
# 缓存完整时可离线复用，不查询最新版或下载资源
cargo xtask runtimes --target x86_64-unknown-linux-gnu --offline
```

常规 `cargo xtask build` 自动准备运行时，无需额外执行以上命令。
缓存为 `target/bundled-runtimes/<target>/runtimes`；发布到
`dist/<target>/<profile>/runtimes`，同时作为 Tauri resources 纳入安装包。
Linux 上构建 Windows 时只下载 Windows 分发，不执行 Windows Python 或 Node。
uv/Python 的下载由构建主机 uv 处理，目标 uv 和 Node 下载后校验官方 SHA-256。
发布前校验完整文件树，在独立暂存目录准备完成后替换应用管理的 runtimes 目录。
离线缓存缺失或损坏会明确失败；不生成缺少解释器的“成功”产物。

Unix 入口在构建时规范化为可独立复制的文件，npm/npx 使用相对路径启动器。
这是为了适配 [Tauri 的逐文件资源复制](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/bundle/settings.rs)，
避免符号链接解引用后 npm 的模块入口改变。分发包不包含构建暂存目录的绝对链接。

```text
runtimes/
  manifest.json
  python/          # 完整基础 Python，稳定路径不包含补丁版本
  node/            # 完整 Node 分发，含 npm/npx 及许可证
  uv/              # uv/uvx
```

应用通过宿主传入的资源目录定位运行时，独立 server 默认查找可执行文件旁的 runtimes。
安装资源可只读；包管理、解释器探测及脚本都不向基础 Python 安装依赖。

## workspace 作用域

`execute_script` 的 Python 解释器首次使用时，调用内置 uv，为 Agent 绑定的
workspace 创建 `.venv`。之后直接运行 `.venv/bin/python`，Windows 使用
`.venv/Scripts/python.exe`。不通过 `uv run` 隐式解析项目、切换 Python 或下载解释器。
单次脚本的 cwd 不改变环境归属。

同一 workspace 的父子 Agent、多个会话共享一个 `.venv`；不同 workspace 隔离。
初始化使用 `.dolores/python.lock` 跨线程、跨进程串行协调，锁仅覆盖准备阶段，
不串行执行实际脚本。已有 `.venv` 必须能运行 Python 3.13，且 prefix 确实指向它。
不兼容、损坏、只读目录均明确报错，保留用户文件，不静默删除或改用系统 Python。

Brush、Lua、PowerShell 的脚本子进程及 terminal 创建执行环境时，也准备 workspace
Python，使在 shell 中运行 python、uv、node 与直接选择解释器一致。
单独使用内嵌 Brush/Lua 且未准备运行时资源时仍可使用内嵌能力。
MCP 的 python 命令默认使用其配置上下文绑定的 workspace 环境；node/npm/npx、uv/uvx
默认使用内置版本。显式可执行路径及 MCP 外部默认环境是主动覆盖；PowerShell
仍通过外部环境配置。catalog 测试使用独立测试 workspace。
uv/uvx 通过显式的内置 Python 路径启动，不依赖系统是否装有 Python；workspace
执行环境则将该路径切换为自己的 venv。运行时禁止自动下载解释器。

安装项目依赖可以使用：

```bash
uv pip install --python .venv/bin/python numpy requests
# Windows: uv pip install --python .venv/Scripts/python.exe numpy requests
```

应用不会自动向每个项目预装第三方库。项目应自行保存 requirements 或锁文件。
移动应用或 workspace 后，已有 venv 可能失效；根据项目依赖声明重建即可。
内置 Python 使用稳定目录，应用原地升级 3.13 补丁版本不会主动改变该路径。

## 安装器边界

已移除 fnm Node 与 uv/Python 内置安装器、专用 helper 和 fnm 应用依赖。
通用 ZIP/tar.gz 导入、自定义安装任务、外部资源登记仍保留，与内置运行时独立。
应用当前声明不再包含的内置安装器退出目录；既有用户资源和历史任务保留。
