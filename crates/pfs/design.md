# PFS（Process File System）设计说明

本文档记录对本项目的整体理解：目标、架构、数据布局、IPC 与运行时行为，以及与实现细节一致的设计决策。可作为后续维护与演进的主参考（与历史稿 `design/pfs-design.md` 如有出入，以**当前代码与本文件**为准）。

---

## 1. 项目定位

**PFS** 是一套「把受监督进程当作一组可读写的 **类 procfs 文件树**」的工具：

- 由 **`pfs-server`** 长期在本地运行，负责 **spawn** 子进程、维护每进程目录、合并标准输出到一个文件。
- 由 **`pfs`** CLI（`pfs-client`）连接服务器，下发 **spawn / send / kill / list / …**，并在本机 **`proc_base`** 目录下读写与各进程对应的文件。
- 「文件系统」是 **真实磁盘目录 + JSON/metadata 文件**：便于脚本与调试；进程结束后对应目录会由 server 清理。

核心理念：

- **`proc_base`**（客户端约定的 `proc` 根路径，规范化为绝对路径字符串）是唯一的空间划分键：**不再使用 `group` 子目录**。活进程磁盘布局为 **`{proc_base}/running/{pfs_pid}/`**，结束进程归档到 **`{proc_base}/history/{pfs_pid}/`**。
- **`pfs_pid`**：PFS 逻辑 PID，使用 UUID v4 的 `u128` 值并以 32 位小写 hex 显示/作为目录名，与 **OS PID**（`status.os_pid`）区分。若分配到的 `{proc_base}/running/{pfs_pid}/` 已存在，spawn 前会删除旧目录再创建新目录；进程结束后会移动到 `history/` 保留诊断文件。

---

## 2. 仓库与工作区

| 成员 crate | 角色 |
|-----------|------|
| **`pfs-common`** | 共享类型、IPC 载荷定义、wire 帧编解码、服务端/客户端配置结构 |
| **`pfs-server`** | TCP IPC、极简 Web UI、`GroupManager`/工作区、`ProcessManager`、PTY（Unix）或管道（Windows）、写盘、优雅关闭 |
| **`pfs-client`** | CLI `pfs`、与服务器的请求/应答、解析本机 `proc_base` |

工作区：`edition = "2021"`，异步运行时 **Tokio**。

其他目录：`references/` 等为参考代码，**不属于 PFS 产品构建边界**。

---

## 3. 磁盘布局

```text
{proc_base}/
  running/
    {hex_pid}/
      comm
      status
      stdout
      ...
  history/
    {hex_pid}/
      comm
      status
      stdout
      ...
```

`running/{hex_pid}/` 表示当前可 `send/kill/resize` 的进程；`history/{hex_pid}/` 表示结束后的只读诊断快照。升级兼容时，旧版根目录下的数字 `{proc_base}/{pid}/` 仍会被启动维护扫描并归档。

每个受监督进程对应一个目录（实现见 `file_writer`、运行时由 `process` 模块追加输出）：

| 文件/目录（常见） | 含义 |
|------------------|------|
| **`status`** | JSON：`ProcessStatus`（状态、exit、时间、`proc_base`、信号说明等）；旧版若曾写 `"group"` 键， serde 会通过 **`alias = "group"`** 反序列化到 **`proc_base`** |
| **`comm`** | 逻辑名（人类可读名称） |
| **`cmdline`** | JSON 数组，完整命令行 |
| **`exe_path` / `cwd` / `environ` / `start_time` / `pty_size` 等** | 元数据，便于巡检与对齐 Linux proc 体感 |
| **`stdout`** | **合并后的终端输出**：stderr 在实现上汇入 stdout **不单独建 `stderr` 文件**；协议层仍可把 `stderr` 当作语义别名指向同一捕获 |

## 4. 架构鸟瞰

```
┌─────────────┐     TCP binary + JSON payload      ┌─────────────┐
│  pfs (CLI)  │ ◄────────────────────────────────► │ pfs-server  │
│ pfs-client  │     (WireMessage 1+4+N bytes)       │ IPC + Web   │
└──────┬──────┘                                     └──────┬──────┘
       │                                                    │
       │ proc_base_absolute(cwd, config)                   │ get_or_create(proc_base)
       ▼                                                    ▼
  {cwd}/proc_dir/                                      内存 Group + 磁盘 {proc_base}/running/{pid}/
```

- **工作区**：在服务器内部仍称 `Group`，但语义是 **「某一个 `proc_base` 对应的 workspace」**：`proc_dir` 即为该 **`proc_base` 规范化后的路径**。
- **`ProcessManager`**：对外 API（spawn/send/list/kill/get_status/resize）与 **`GroupManager`** 协作；不包含「全局服务端 proc 根目录」的布局逻辑——**服务端不再把所有进程挂载到单一的 `proc_root/group/...` 树下**。
- **`ServerConfig.proc_root`**：配置与 CLI 仍存在，用于历史/兼容或未决功能；**当前实现不把它作为进程文件的根**。若需在文档外再次启用，属产品决策。

---

## 5. IPC 协议（`pfs-common::protocol`）

### 5.1 帧格式

- **1 byte**：消息类型常量（如 `TYPE_SPAWN_REQ`）。
- **4 bytes**：大端载荷长度。
- **N bytes**：**JSON** 序列化的载荷（`serde_json`）。

同一 TCP 连接上 **请求→响应** 成对处理（客户端 `PfsClient::request` 读回一条）。

### 5.2 消息类型（节选）

已实现处理（`server::handle_message`）：Spawn、Send、List、Kill、Status、Resize。

**保留**：`TYPE_STREAM_*` / `StreamRequest` 在协议文件中定义，**服务端当前未挂载 stream 处理器**——可视为为未来「流式读文件/SSE」预留。

### 5.3 载荷要点

所有与进程定位相关的请求携带 **`proc_base: String`**（规范化的客户端 `proc` 目录绝对路径）。

- **`ListRequest.proc_base: Option<String>`**
  - `Some(path)`：只列该工作区内当前 server 内存中托管的进程。
  - `None`：列出 **当前服务器会话已注册的全部工作区** 中仍在内存托管的进程；`list` 不扫描磁盘快照。

### 5.4 兼容性

磁盘与 JSON 字段：旧数据中 **`group` 会通过 serde alias 映射为 `proc_base`**，以避免升级后无法读历史 `status`。

---

## 6. 服务端运行时

### 6.1 进程与 I/O

- **Unix**：**PTY**（`pty-process`，异步），支持初始行列与 resize 消息写到子进程 stdin 侧的控制通道。
- **Windows**：**ConPTY**（`conpty`），支持交互程序、合并终端输出与 resize。
- Supervisor 任务在 **`ProcessHandle.supervise`**（`Mutex<Option<JoinHandle>>`）中持有，**优雅关闭时可 `take` 后 await**，避免与生硬删目录竞态。
- 进程自然退出或被 kill 后，单进程 supervisor 以 `wait()` 结果作为权威生命周期事件，随后 `ProcessManager` 会从内存表移除该进程并将 `{proc_base}/running/{pid}/` 移动到 `{proc_base}/history/{pid}/`。PTY/ConPTY 的 stdout EOF 只视为 I/O 事件，不作为进程退出依据。
- `ProcessManager` 另有一个低频全局 liveness sweep：周期性检查内存中 running handle 的 OS PID 是否仍存在；若进程已消失但 supervisor 未完成，则取消 token、尽力停止 supervisor、标记 orphan 并归档目录。这是兜底机制，不替代 per-process `wait()`。

### 6.2 信号与杀进程

- **运行中**：`Group::kill` 取消 token + Unix `kill(pid, sig)` / Windows `TerminateProcess`。
- **服务器全局优雅关闭（Ctrl+C）**（`shutdown_graceful`）：
  1. 对所有子进程做 **interrupt 语义**（`child_signal`: Unix SIGINT；Windows 尽量模拟 Ctrl+C）。
  2. **等待约 5 秒**。
  3. 仍存活则 **force kill**。
  4. 取消 supervise、join（若可取）、**归档 `{proc_base}/running/{pid}/` 目录**、从映射表移除。

### 6.3 Orphan（孤儿）与 Stale（陈旧目录）

- **范围**：只对 **已注册的 `proc_base` 路径**（或 **`get_or_create` 首次登记时**在该路径跑一次维护）执行；不是全机扫描。
- **Orphan**：磁盘上仍为 `running`、但 **OS PID 已不存在** → 将状态改为 **Error**，记录 `signal: "orphan"` 等。
- **Stale**：对 **已退出 / 被杀 / 错误**，或 **`running` 但 OS PID 已死且 status 可读**等规则下的目录树做选择性归档（启动维护与实现细节以 `workspace_*_sync` 为准）。

### 6.4 `GroupManager::get_or_create`

- **`create_dir_all` + canonicalize**：得到稳定键字符串与 **`Group.proc_dir`**。
- 对每个新键可能触发一次 **`workspace_stale_cleanup_sync`** + **`workspace_orphan_scan_sync`**（blocking task）。

---

## 7. 客户端（CLI）

### 7.1 全局选项（概念）

- **`--server`**：覆盖配置文件中的服务端地址。
- **`--cwd`**：解析配置与 **`proc_base`** 时的工作目录；默认当前目录。
- **`--config`**：显式 YAML；否则从 **`--cwd`** 起向上查找 **`.pfs/config.yaml`**。

**已移除**：`--group`；不再用路径哈希当 group 名。

### 7.2 `proc_base` 解析（`proc_base.rs`）

- **`proc_dir`** 来自 `ClientConfig` 或默认 **`./proc`**。
- **`proc_base_absolute`**：`cwd.join(proc_dir)` → `create_dir_all` → **`canonicalize`**（失败则退回原路径）→ 字符串供所有 IPC 使用。
- **`proc_pid_dir`**：活进程为 `{proc_base}/running/{pid}`，历史快照为 `{proc_base}/history/{pid}`。

### 7.3 子命令（与实现一致）

| 命令 | 作用 |
|------|------|
| **`spawn`** | 提交 `SpawnRequest`；`<exe>` 后的参数原样传给目标进程（包括 `-`/`--` 开头的参数）；打印 PFS pid、OS pid、`proc_dir`；可用 `--wait SECONDS` 在启动后等待并打印当前 stdout 快照 |
| **`send`** | 写 stdin；默认 **C 风格转义**（`\n` `\xHH` 等），**`--raw`** 原样文本字节；**`--file PATH`** 读取文件 bytes 原样发送，`--file -` 从 stdin 读到 EOF |
| **`list`** | 默认带 **当前 `proc_base`**，只列当前 server 内存中的托管进程；**`--all`** 发 `proc_base: None` |
| **`kill` / `status`** | 携带 `proc_base` + `pid` |
| **`clean`** | 请求当前 server 的 `list(proc_base)`，本地删除不在 server 内存托管列表中的 `running/{pid}` / 旧版根数字目录，以及 `history/` 归档；可指定单个 pid，`--dry-run` 只打印 |
| **`server status`** | 连通性 + 一次 `list` 统计（`ListRequest { proc_base: None }`） |

---

## 8. Web UI（极简 HTTP）

- 默认监听地址由 **`ServerConfig.web_addr`** 控制（如 `127.0.0.1:9528`）。
- **`GET /`**：内嵌 HTML 表格，轮询 **`GET /api/processes`**（等价于 `list(None)`）。
- **`GET /api/process?pid=…&proc_base=…`**：URL 编码的 `proc_base` + hex pid，返回单进程 JSON。
- **`GET /files?path=…`**：URL 编码的**绝对文件路径**，若存在且为普通文件则返回内容（**无 chroot 校验**，信任本地使用场景）。

依赖 **`urlencoding`** 做 query 解码。

---

## 9. 配置项说明

### 9.1 客户端 `.pfs/config.yaml`

- **`server.addr`**：IPC 地址。
- **`proc_dir`**：相对「项目根」（发现配置时所在目录链）的进程根，默认 `./proc`。

### 9.2 服务端 YAML / CLI

- **`listen_addr`**：IPC，默认 `127.0.0.1:9527`。
- **`web_addr`**：Web，默认 `127.0.0.1:9528`。
- **`proc_root`**：仍存在字段，**当前不参与进程树布局**。
- **`auto_clean_minutes`**：**配置结构中有字段，代码路径未接入定时清理**（若实现需与 `proc_base` 工作区策略对齐）。

---

## 10. 跨平台与构建

- **Linux/Mac**：PTY + `libc` 发信号。
- **Windows**：ConPTY + `TerminateProcess`；Ctrl+C 模拟在 `child_signal` 中处理。
- 交叉检查：可在 Windows 宿主上对 **`x86_64-unknown-linux-gnu`** 做 `cargo check -p pfs-server` 以验证 Unix 路径编译。

---

## 11. 已知局限与扩展方向

1. **Stream 协议**：已定义消息类型，**未实现**服务端 handler 与客户端命令。
2. **`auto_clean_minutes`**：未接线。
3. **`list --all` 的语义**：仅覆盖 **本服务器进程内已见过的工作区** 中仍由当前 server 内存托管的进程；**不是**全磁盘发现其他项目的 `proc`，也不读取旧的磁盘快照。
4. **Web `/files`**：按绝对路径读盘，适合开发机；多租户或远程场景需加路径白名单或 token。
5. **网络文件系统 / 远程 `proc_base`**：当前假设客户端与服务器对 **同一 `proc_base` 路径** 有一致视图（典型为同一台机器）。

---

## 12. 术语对照

| 术语 | 含义 |
|------|------|
| **`proc_base`** | 客户端项目级 `proc` 目录的绝对规范路径；IPC 必填（除 list 可选用 None 表示全部已注册工作区） |
| **PFS `pid`** | 目录名中的逻辑进程号 |
| **`os_pid`** | 操作系统进程 ID |
| **Workspace / `Group`（代码名）** | 服务器对每个 `proc_base` 的一把锁 + 内存中的 `ProcessHandle` 表 |

---

## 13. 文档维护

- 协议或磁盘格式变更时，应同步更新本节与 **`pfs-common`** 类型上的 serde 语义。
- 若重新引入「服务端统一根目录」或「自动清理」，需明确与 **`proc_base` 分布式布局**之间的关系，避免两种模型混用且无文档。

---

*文末：本文件旨在保存当前对 PFS 的完整认识；具体行为以源代码为准。*
