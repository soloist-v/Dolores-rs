# 安装器与受管理资源

设置中的 **Environments & installers** 是统一入口；MCP 设置工具栏也可打开同一个管理器。安装在连接的服务主机上执行，手机浏览器和桌面客户端使用相同的 HTTP 接口与 WebSocket 通知。

## 模型与代码边界

- `dolores-core::installation`：协议、安装计划、任务状态、环境与浏览器扩展的类型。
- `dolores-infra::installers`：包校验、Brush 执行、进程生命周期、SQLite 事务、资源解析。
- `dolores-server::api::installers`：可嵌入服务的应用接口。server 仍然只有 lib。
- `apps/sidecar/src/features/installations`：资源列表、安装器列表、输入与计划确认、任务与日志；API 在 `src/api/installations.ts`。
- Python/Node/uv 运行时由 xtask 随应用发布，不经过安装器；详见 [内置运行时](bundled-runtimes.md)。

安装器包、计划、任务、资源分别具有独立身份。资源 ID 由宿主生成；安装器只能声明语义 key，不能指定数据库 ID。包内容以 BLAKE3 标识，`id + version` 不能覆盖已有内容，删除后也保留版本摘要约束。删除安装器只移除目录中的注册项，任务固定引用的包仍可用于验证。

## 先计划、再占用、最后执行

```mermaid
flowchart LR
    A[导入 ZIP / tar.gz] --> B[校验并保存安装器包]
    B --> C[解析输入与输出身份，生成不可变计划]
    C --> D[事务创建任务并占用全部资源键与身份]
    D --> E[受管理子进程中的 Brush]
    E --> F[安装脚本返回结构化结果]
    F --> G[verify 脚本与宿主检查]
    G --> H[事务提交资源、成功状态、通知 outbox]
    H --> I[广播轻量通知，客户端查询数据]
```

每个输出同时具有两个唯一约束：

1. 安装器作者声明的 `key`，可以用于单实例、一次性任务等策略。
2. 宿主从类型和目标计算的资源身份。环境使用 `(runtime, root)`；浏览器扩展使用 `(browser, profile, extensionId)`。即使两个安装器声明不同 key，同一个资源身份也不能并发安装。

计划在一小时后过期。启动任务在一个 SQLite 写事务中占用所有输出，并创建任务；任何冲突都会回滚整个事务，脚本尚未启动。同一个计划重复启动返回原来的任务，不会重复执行。成功结果必须精确匹配计划中的非空输出集合，包括 key、类型和资源身份。

目录身份解析已有祖先的符号链接，Windows 上统一大小写。应用目录内的资源路径保存为 `${exe_dir}/...`，其他路径保持绝对路径。数据库中的目录身份也使用可迁移路径，因此移动应用目录不会绕开已有占用。

`lifetime: registered` 在移除资源注册后释放 key 和身份；`lifetime: forever` 保留成功凭据，即使资源已从列表移除，也不能重新运行同一个一次性输出。

## 制作安装器包

只接受预先制作的 ZIP 或 gzip 压缩的 tar（`.tar.gz`、`.tgz`、`.gz`）。单独 gzip 压缩一个脚本不是安装器包。包根目录必须直接包含 `manifest.yaml`，没有自动去除外层目录的隐式规则。

```text
manifest.yaml
install.sh
verify.sh
icon.png                   # 可选
resources/
  linux-x86_64/helper
  windows-x86_64/helper.exe
```

环境安装器示例：

```yaml
protocol: 1
id: example.python
version: 1.0.0
name: Python environment
description: Install Python from the runtime bundled with this package.
icon: icon.png
platforms: [linux-x86_64, windows-x86_64]
inputs:
  name:
    label: Environment name
    kind: string
  target:
    label: Installation directory on the host
    kind: directory
    default: ${exe_dir}/bin/python
outputs:
  - kind: environment
    runtime: python
    root: ${input.target}
    key: environment:python:${input.target}
    lifetime: registered
scripts:
  install: install.sh
  verify: verify.sh
resources:
  - resources/linux-x86_64/helper
  - resources/windows-x86_64/helper.exe
requires: [dolores]
```

输入支持 `string`、`directory`、`choice`、`string_list`，`choice` 必须声明 `choices`。所有声明的输入均需非空值，可以指定 `default`。`string_list` 使用 JSON 字符串数组传输，界面每行编辑一项，空数组有效。目录输入是在服务主机上解析的路径，不是手机上的目录。

目标与 key 模板支持 `${input.NAME}`、`${host.os}`、`${host.arch}`、`${exe_dir}`。模板只展开一遍，输入内容不会被递归当作模板或 shell 源代码。输出必须在计划阶段可预测；安装器不能到执行完毕才决定自己要占用哪个资源。

导入只进行声明校验与文件提取，不运行安装、验证或探测命令。压缩包上限 128 MiB、解压上限 512 MiB、最多 20,000 个条目。拒绝绝对路径、目录穿越、链接、设备条目、重复文件名及不可移植的 Windows 设备名称。图标支持 PNG、JPEG、WebP。

## Brush 执行协议

使用固定版本 `brush-core 0.5.0` 与 `brush-builtins 0.2.0` 嵌入解释器，不依赖主机安装 Bash。每个阶段启动独立的非交互 shell，不加载用户 profile/rc；阶段之间通过任务目录与结果文件交换数据。

每个任务运行在独立的应用子进程中。桌面入口必须在 GUI、日志和单实例插件初始化之前调用 `dolores_server::run_worker_if_requested()`。自定义宿主也可以通过 `InstallationManager::with_worker` 提供自己的 worker 启动命令；请求文件通过 `DOLORES_INSTALLER_REQUEST` 环境变量传递。

脚本环境变量：

| 变量 | 内容 |
| --- | --- |
| `DOLORES_INPUT_NAME` | 对应输入；输入名称转为大写，`.`、`-` 转为 `_` |
| `DOLORES_PACKAGE_DIR` | 固定版本的包目录 |
| `DOLORES_JOB_DIR` | 此任务独立的可写工作目录 |
| `DOLORES_PLAN_FILE` | worker 请求 JSON，内含 `plan` 和宿主路径 |
| `DOLORES_RESULT_FILE` | 结构化结果 JSON 的目标路径 |
| `DOLORES_HOST_OS` / `DOLORES_HOST_ARCH` | 实际执行任务的服务主机平台 |

包目录是不可变输入，脚本应将中间文件写入任务目录或输入中的目标目录。每个阶段执行前后校验包摘要。输入作为 shell 变量注入，路径和参数应始终使用双引号。

宿主内置 `dolores` 命令：

| 命令 | 行为 |
| --- | --- |
| `dolores result 'JSON'` | 原子写入完整结果，并检查计划约束 |
| `dolores environment INDEX node\|python\|uv ROOT NAME` | 检测已有环境，返回第 INDEX 个声明输出；索引从 0 开始 |
| `dolores verify` | 检查当前结果及环境命令/扩展描述 |
| `dolores wait '说明'` | 标记需要用户操作，不提交资源成功 |
| `dolores mkdir PATH` | 创建目录及其父目录 |
| `dolores copy SOURCE DESTINATION` | 复制一个文件，保留源文件权限 |
| `dolores download HTTPS_URL DESTINATION BLAKE3` | 下载到指定文件并核对 BLAKE3；目标必须尚不存在 |
| `dolores extract ARCHIVE DESTINATION` | 使用与导入一致的 ZIP/tar.gz 提取规则 |

`echo`/`printf` 的输出会成为任务日志。输出持续读取，数据库只保存最近 64 KiB 的日志；通知不携带日志正文。外部命令需要由包提供，或在 `requires` 中声明以便计划前检查主机环境。Brush 提供 shell 语法和内置命令，不会自动提供完整 Unix 工具集。Windows 支持取决于 Brush 和包所使用的外部程序；[Brush 上游](https://github.com/reubeno/brush)目前将 Windows 标为 Preview，包必须显式列出实际支持的平台。

推荐脚本以 `set -e` 开始。不能仅通过 `exit 0` 报告安装成功，必须有结果，且 `verify` 阶段通过。

结果示例（可以一次返回多个资源）：

```json
{
  "protocol": 1,
  "resources": [{
    "key": "environment:python:/opt/my-python",
    "name": "My Python",
    "kind": "environment",
    "runtime": "python",
    "root": "/opt/my-python",
    "version": "Python 3.x",
    "commands": {"python": "bin/python3", "python3": "bin/python3"},
    "env": {}
  }]
}
```

命令路径相对环境 root 保存，不依赖全局 PATH。Node 环境必须有 `node/npm/npx`，Python 必须有 `python`，uv 必须有 `uv/uvx`，PowerShell 必须有 `pwsh`，Lua 必须有 `lua`。MCP 的外部覆盖按明确选中的默认环境解析，并将命令目录加入进程 PATH；Python/Node 脚本使用内置运行时。

## 浏览器扩展

浏览器扩展输出声明示例：

```yaml
outputs:
  - kind: browser_extension
    browser: chrome
    profile: ${input.profile}
    extensionId: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
    key: browser-extension:chrome:${input.profile}:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
    lifetime: forever
```

结果在相同的 `kind/browser/profile/extensionId` 之外，还需提供 `version`、`installationMethod`、`location`。安装器的 verify 脚本必须确认实际安装状态；宿主检查声明、配置目录与结果位置，不能代替浏览器特定的验证逻辑。

浏览器需要用户确认时，install 阶段调用 `dolores wait '请在浏览器中完成确认'`。此时任务为 `waiting_for_user`，不写入已安装资源。用户确认后点击 **Verify existing installation**，只重跑 verify，不重跑 install。verify 如果仍未满足条件，可以再次调用 `dolores wait`。

不同浏览器、系统与发行渠道有各自的安装要求，复制扩展文件不代表安装已完成。Chrome/Edge 的应用商店、外部注册与企业策略不是同一种安装方式；Firefox 普通发行版还涉及签名要求。制作包时应依据 [Chrome 安装文档](https://developer.chrome.com/docs/extensions/how-to/distribute/install-extensions)、[Edge 分发文档](https://learn.microsoft.com/en-us/microsoft-edge/extensions/developer-guide/alternate-distribution-options)、[Firefox 签名文档](https://extensionworkshop.com/documentation/publish/signing-and-distribution-overview/)选择实现。

Sidecar 不再内置 Node.js 或 Python 安装器；Python 3.13、uv 和 Node.js 随包可用。外部 Node/Python/uv/PowerShell/Lua 环境仍可登记为 MCP 的主动覆盖，其他安装器通过导入包接入。Browser MCP 使用独立扩展和共享原生桥接，扩展弹窗直接复制 MCP 配置，不经过安装器，详见 [浏览器 MCP](../apps/browser-mcp/README.md)。`browser_extension` 结果类型仍供用户导入的浏览器安装器使用。

嵌入方可通过 `ServerOptions.builtin_installers` 提供受信任的静态安装器资源。注册只验证和保存包，不执行脚本；相同归档重启时复用缓存。启动声明是当前内置目录的完整集合，不再声明的内置安装器会移出目录；已安装资源、历史任务和计划引用的文件保留。内置安装器不可从界面或 API 删除。

## 生命周期与恢复

任务状态：`queued → running → succeeded / waiting_for_user / needs_attention / cancelled`。`needs_attention`、`waiting_for_user`、`cancelled` 可验证已有安装，或者由用户明确放弃注册并释放占用；`abandoned` 是终态。

- UI 关闭、手机断开、WebSocket 重连均不取消任务。
- 取消或服务退出会结束任务执行范围：Unix 使用独立进程组和父进程退出检测；Windows 使用设置了 kill-on-close 的 Job Object，并在加入 Job Object 前阻止脚本开始执行。主机意外退出时也会终止 worker 的进程树。
- 一个数据目录同时只允许一个安装器宿主持有文件锁。Unix worker 继承此锁直到退出，避免重启后的恢复与尚未结束的旧脚本重叠。
- 启动时将遗留的 queued/running 任务标为 `needs_attention`，保留资源占用，不自动重跑脚本。
- 文件系统和浏览器修改不能与 SQLite 一起回滚。退出、失败和取消后都保留占用，避免在外部效果未知时重复执行。
- verify 与宿主检查通过后，资源、成功状态及通知 outbox 在同一事务提交。Outbox 广播允许重复投递，客户端按失效通知重新查询；重连也会重新查询。
- 移除资源仅删除注册及默认选择，保留安装文件；删除安装器也不会卸载资源。

安装器脚本以服务宿主的用户权限执行，不是权限沙箱。计划确认页面展示实际目标，再由用户启动执行。

外部默认环境初始为空，安装和登记都不会自动设置默认；这不影响内置 Python、Node.js 和 uv 的可用性。原 `node-environments.json` 的已有记录和用户选择可一次性导入数据库；之后不再读取该文件选择环境，也不再写回。原文件保留。

## 接口

所有接口仍使用 `POST /api/{operation}`，参数置于 `request`：

| operation | 参数 / 返回 |
| --- | --- |
| `installation_overview` | 包、资源、各运行时默认项、最近 100 条任务摘要、主机平台 |
| `import_installer` | `filename, data`（base64）→ 安装器包 |
| `delete_installer` | `digest` |
| `plan_installation` | `digest, inputs` → 不可变计划 |
| `start_installation` | `planId` → 任务，立即返回 |
| `get_install_job` | `id` → 任务详情及日志 |
| `verify_installation` | `id` → 验证任务 |
| `cancel_installation` / `abandon_installation` | `id` |
| `adopt_environment` | `runtime, name, path` → 资源 |
| `set_default_environment` | `runtime, id` |
| `rename_installed_resource` | `id, name` |
| `delete_installed_resource` | `id` |

广播类别是 `entityKind: installation`，可选 `entityId` 用来定位失效实体。客户端先订阅通知再做第一次查询，收到通知后合并刷新请求，WebSocket 重连后重新获取状态。

脚本解释器与内置运行时见 [脚本执行](script-execution.md) 和 [内置运行时](bundled-runtimes.md)。
