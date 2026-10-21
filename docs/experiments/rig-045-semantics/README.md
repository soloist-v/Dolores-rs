# Rig 0.45 语义探针

目的：直接调用当前工作区已经编译的 Rig 0.45.0，核实类型评审中的反例。它验证 SDK 行为，不代表 Dolores 的生产路径已经修正，也不是生命周期状态探索或完整回归测试的替代。

```bash
python3 docs/experiments/rig-045-semantics/run.py
```

脚本按依赖记录确认版本，在临时目录编译和执行 [probe.rs](probe.rs)，不下载依赖、不调用远端服务。若没有编译产物，先执行 `cargo build -p dolores-core --offline`；使用自定义构建目录时传入 `--deps /absolute/path/to/debug/deps`。

八项断言分别核实：

1. 错误 JSON 仍可能产生有内容的 `arguments` 对象；必须另外检查 `invalid_arguments`。
2. SDK 工具输出可以保留真正的 JSON 内容块。
3. 本地补发的 `CallId` 不能通过显示字符串重建，否则会变成 provider ID。
4. `response.message()` 保留来源和停止状态，从 `choice` 手工重建则丢失这些信息。
5. 参数合法不代表调用完整，`tool_calls()` 也包含 `unfinished_calls()` 中的调用。
6. 重复的 wire call ID 按出现次数匹配结果，不能用集合去重。
7. `Conversation` 已经拥有消息身份及变更归并能力。
8. SDK 请求允许 assistant 尾部，不需要补造空 user 消息。

流中断时 `Streamed::partial()` 的边界通过已安装源码及其 `streaming/tests.rs` 核对；本探针没有建立流式或 HTTP 夹具。对应的生产回归仍应覆盖在 [协议测试](../../../crates/dolores-infra/src/agent/execution/protocol_tests.rs) 中。
