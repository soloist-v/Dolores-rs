# 脚本执行与运行时

`execute_script` 替代 `shell_command`。单行和多行都作为完整脚本执行，默认使用内嵌 Brush。调用只选择解释器和脚本，不接受解释器程序路径或环境 ID。

```json
{
  "interpreter": "python",
  "script": "import numpy as np\nimport requests\nprint(np.arange(3))",
  "cwd": ".",
  "timeout_ms": 30000
}
```

`interpreter` 是 `dolores_core::script::Interpreter` 枚举；省略时为 `brush`。

| 解释器 | 环境类型 / 启动方式 |
| --- | --- |
| brush | 内置 Brush，不需要外部环境 |
| python | 内置 Python 3.13 创建的 workspace `.venv`；UTF-8、无缓冲输出，从 cwd 导入本地模块 |
| powershell | 默认 PowerShell 环境的 `pwsh`（可登记 Windows PowerShell）；不加载 profile，非交互执行 `.ps1` |
| lua | 静态内嵌 Lua 5.4，无需安装或设置 Lua 默认环境；支持标准库、cwd 纯 Lua 模块和 `require('json')` |
| javascript | 内置 Node.js 的 `node`，ES module，支持顶层 await |
| typescript | 同一个内置 Node.js 环境，使用 `--input-type=module-typescript`；需要支持该选项的 Node，例如 22.18+ / 24+ |

TypeScript 只提供 Node 原生可擦除类型支持，不做类型检查、tsconfig 处理或完整转译。含 enum、需转换的 namespace 等脚本由 Node 返回错误。JavaScript/TypeScript 从 cwd 解析相对导入和依赖，不从私有脚本附件目录解析。安装器不会为脚本隐式下载执行器或依赖。

## 内嵌 Lua

Lua 通过 [mlua](https://github.com/mlua-rs/mlua) 的 `lua54`、`vendored` 功能静态编译进应用，无需主机安装 Lua。每次调用在独立 worker 中新建 Lua VM，沿用统一的超时、取消、进程树回收及输出附件机制，`os.exit()` 也只结束本次 worker。

默认加载基础函数及 `math`、`string`、`table`、`utf8`、`coroutine`、`io`、`os`、`package` 标准库；采用 mlua 的安全加载模式，不加载 `debug` 和原生 C 扩展。`require()` 从 `cwd` 下的 `?.lua` 或 `?/init.lua` 加载纯 Lua 模块，不从私有脚本附件目录查找，也不读取主机的 Lua 模块路径。`arg[0]` 为实际脚本附件路径。标准输入为 EOF，stdout/stderr 无缓冲，出错时保留脚本文件名和行号。

额外内置 `json` 模块：

```lua
local json = require('json')
local input = json.decode('{"values":[1,2,3],"optional":null}')
local sum = 0
for _, value in ipairs(input.values) do sum = sum + value end
print(json.encode({sum = sum, optional = json.null, empty = json.array()}))
```

`json.encode`、`json.decode` 支持 Unicode，并区分空对象、空数组和 null；`json.null` 表示 JSON null，`json.array()` 创建空数组，`json.array(table)` 将表显式标为数组。对象使用字符串 key，数组使用从 1 开始的连续整数 key。编码时拒绝混合表、稀疏表、循环表、非有限数及不支持的值，避免静默丢失数据。

`io` 与 `os` 提供常规文件和进程能力；`os.execute()` 使用操作系统 shell，Windows 上通常是 `cmd.exe`，与内嵌 Brush 的 Bash 语法不同。子进程继承已选默认环境的 PATH，但 `interpreter: lua` 始终使用内嵌 VM，不受外部 Lua 默认项影响。

## 内置运行时与项目依赖

Python 3.13、uv 和 Node.js 随发布包分发，无需安装或默认环境登记。
首次准备 workspace 的 Python 执行环境时创建 `.venv`；直接选择 Python、
通过 Brush/Lua/PowerShell 子进程或 terminal 调用 Python 使用相同环境。
不同 workspace 隔离，同一 workspace 的 Agent 共享；单次 cwd 不改变其归属。
现有环境先验证，失败不覆盖用户文件；初始化有 workspace 跨进程锁。

JavaScript/TypeScript 始终使用内置 Node；PowerShell 仍使用外部默认环境。
MCP 可以通过显式路径或外部默认环境主动覆盖内置命令。
具体布局、构建参数、依赖安装和验证见 [内置运行时](bundled-runtimes.md)。

## 执行与生命周期

`dolores-infra::execution` 包含解释器准备、共享 Brush 实现、输出截取、进程管理、worker 和公共执行器；工具负责参数、cwd 和环境解析。安装器提供自身的 `dolores` builtin，复用同一个 Brush 实现和进程管理。

每次脚本调用运行在独立应用 worker，worker 加入 Unix 进程组 / Windows Job Object 后才开始执行。脚本结束、超时、取消或服务退出都会清理进程树。应用宿主须在创建 Tokio runtime、GUI、日志和单实例初始化前调用：

```rust
if dolores_server::run_worker_if_requested() {
    return;
}
```

这个入口同时处理脚本 worker 和安装器 worker。`dolores-server` 仍是 lib；worker 二进制由 apps 宿主提供。

工具实例和公共执行器沿用工具运行时的 Arc 继承，子 Agent 与父 Agent 共享同一实例。每次调用创建新脚本状态及私有附件，不共享 cwd、变量、函数和后台进程；需要交互和跨调用进程状态时使用 `terminal`。

结果包含 `ok`、`exit_code`、`timed_out`、`cancelled`、`wall_time_ms`、解释器、cwd、stdout/stderr 摘要。输出流式写入附件，内存只保留有界首尾预览；截断时返回完整日志路径。stdin 为 EOF，解释器保留原生退出语义，不自动注入 `set -e`。

Brush 提供 Bash 兼容语法，不附带 Unix 外部命令。Windows 上依赖主机实际程序；信号、作业控制及进程替换等特性受 Brush 的 Windows 支持范围限制。

## 验证

```bash
cargo test -p dolores-infra --lib
cargo test -p dolores-server --test installations
# 明确启用网络集成测试；所有下载和安装都位于临时目录：
DOLORES_RUNTIME_TEST_DIR="$PWD/dist/x86_64-unknown-linux-gnu/release/runtimes" cargo test -p dolores-infra --lib moved_bundle_concurrent_workspace_initialization_and_dependencies_are_isolated -- --ignored --nocapture
npm --prefix apps/sidecar run build
```

协议参考：[uv Python 环境](https://docs.astral.sh/uv/pip/environments/)、[uv Python 安装](https://docs.astral.sh/uv/guides/install-python/)、[Node CLI](https://nodejs.org/api/cli.html)、[Node TypeScript](https://nodejs.org/api/typescript.html)。
