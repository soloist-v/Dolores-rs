# dolores-infra

Dolores 的 SQLite、工件、provider、本地工具和 MCP 实现库，依赖 `dolores-core`，不依赖 server 或 Tauri。

新存储入口是 [`store`](src/store/mod.rs)，其业务变更和结果能力由 core 的 [`commit`](../dolores-core/src/commit/mod.rs) 定义。事实、索引、回执和 outbox 同事务提交；API 调用成功表示 COMMIT 已完成。

整体重构期间，此 crate 也暂存从原 core 迁入的产品执行器、多库存储、配置和事件路径，`dolores-server` 仍使用它们。它们不代表最终边界，新 Store 尚未接管真实产品数据。后续将按 [目标架构](../../docs/dolores-target-architecture.md) 替换并删除，实际进度与验证范围见 [实施记录](../../docs/dolores-target-implementation.md)。

```bash
cargo test -p dolores-infra --test store --offline
cargo test -p dolores-infra -p dolores-server --offline
```

协议测试需要允许本机回环监听。
