# dolores-server

嵌入式 Axum 服务库，没有服务二进制，也不依赖 Tauri。Sidecar 在启动时创建服务，退出进程时关闭；关闭主窗口或进入后台不会关闭服务。

```text
src/
├── application/   # 从 core/service 迁入的应用编排、会话、模型和 MCP 服务
├── api/           # 按领域拆分的 DTO、查询聚合、设置、输入与事件投影
├── runtime.rs     # core 实例、data home 重建和事件桥的生命周期
├── operations.rs  # HTTP 参数解码与应用操作映射
├── http.rs        # Axum 路由、WebSocket、静态资源与跨源处理
├── events.rs      # 轻量广播、序列号和可查询的瞬时状态
└── lib.rs         # Server::start / Server::shutdown、监听地址和静态资源注入
```

`dolores-core` 保存新架构的身份、提交契约和会话状态机；`dolores-infra` 实现 SQLite 和外部依赖，现有产品执行链路也暂存于此。二者均不依赖 server。新单库尚未接管产品数据，实际进度见 [实施记录](../../docs/dolores-target-implementation.md)。前端业务统一通过 HTTP 查询或修改数据，窗口、托盘和工作区打开等能力保留在 Tauri。

## 协议

- `POST /api/<operation>`：camelCase JSON 参数，返回现有 Sidecar DTO；无返回值操作响应 204，查询缺失的可选对象响应 JSON null。
- `GET /api/events`：升级到 WebSocket。服务端先订阅广播，再发送 `ready`，前端收到后才发起首次 HTTP 查询。
- `changed` 通知只有主题、资源标识、序列号和数据分类，不包含聊天内容、错误详情或运行状态数据。每个连接拥有独立广播接收器。
- 普通数据通知使前端重新查询业务接口；运行态通知通过 `event_state` 查询当前资源状态。`event_states` 提供连接初始化和重连时的瞬时状态快照。
- 重连、序列缺口、接收器积压的 `resync`、页面重新可见都会使前端重新同步。查询途中收到的通知会保留并继续刷新。
- 静态文件由宿主注入 `WebAsset`。Sidecar 编译时嵌入前端构建产物，手机直接访问显示的 LAN 地址即可加载界面和 API。

服务以进程运行时为单位广播。当前 Sidecar 使用单个 core 数据目录；data home 修改后会停止旧运行时并重建，随后通知客户端重新同步。通知是缓存失效提示，HTTP 查询是数据来源，不承诺离线期间逐条重放通知。

```rust,no_run
# async fn example() -> anyhow::Result<()> {
let mut server = dolores_server::Server::start(dolores_server::ServerOptions::default()).await?;
println!("{}", server.info.local_url);
// 宿主退出时：
server.shutdown().await;
# Ok(())
# }
```

默认绑定 `0.0.0.0` 的可用临时端口；宿主可以指定 `bind`、`data_home` 和前端资源。地址信息包含默认路由对应的 LAN 地址及本机地址。当前监听范围面向局域网访问。

```bash
cargo test -p dolores-server
cargo test -p dolores-core -p dolores-infra
```
