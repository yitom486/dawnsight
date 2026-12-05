---
name: dawnsight-mcp-tool
description: Dawnsight MCP/Agent 工具开发与强制协议黑盒验收流程。在新增 MCP 工具、或修改现有工具参数、profile 权限、输出契约、副作用与快照隔离机制时必须使用。
---

# Dawnsight MCP 工具开发与黑盒验收

新增或修改任何 MCP/Agent 工具的参数、权限、输出或副作用时，按以下五步依次落地，缺一不可。

## 五步变更清单

1. **契约层**：[`crates/dawnsight-core/src/tool_contract.rs`](../../../crates/dawnsight-core/src/tool_contract.rs)
   - 定义工具名、入参/出参结构与适用 profile 范围。
2. **策略层**：[`crates/dawnsight-mcp/src/policy.rs`](../../../crates/dawnsight-mcp/src/policy.rs)
   - 配置按用途（profile / scope）授权规则；确保 `tools/list` 暴露列表与 `tools/call` 执行校验保持一致。
3. **服务与并发层**：[`server.rs`](../../../crates/dawnsight-mcp/src/server.rs)、[`executor.rs`](../../../crates/dawnsight-mcp/src/executor.rs)、[`snapshot.rs`](../../../crates/dawnsight-mcp/src/snapshot.rs)
   - 只读工具经有界 worker 并行执行，写入工具保持独占。
   - 主进程上下文通过 `.dawnsight/agent-context.json` 只读快照读取，避免跨进程锁竞争或直接触碰原生句柄。
4. **工具实现层**：[`crates/dawnsight-mcp/src/tools.rs`](../../../crates/dawnsight-mcp/src/tools.rs)、[`evidence.rs`](../../../crates/dawnsight-mcp/src/evidence.rs)
   - 外部媒体工具或截帧依赖必须提供 `#[cfg(feature = "test-support")]` 确定性 fixture seam，同时仍经过生产 handler 与真实 MCP transport。
   - 报错遵循 `{ code, message, details? }` 业务隔离规范（见 [`.cursor/rules/errors.mdc`](../../../.cursor/rules/errors.mdc)），不向 `message` 泄露媒体绝对路径、stderr、serde 或工具名。
5. **协议级黑盒测试**：[`crates/dawnsight-mcp/tests/chapter_blackbox_stdio.rs`](../../../crates/dawnsight-mcp/tests/chapter_blackbox_stdio.rs)
   - 必须通过真实 stdio JSON-RPC `initialize → tools/list → tools/call` 链路调用，不能只测内部 Rust 函数或静态 `tools/list`。

## 黑盒验收强制覆盖矩阵

每个新增或改动的工具至少覆盖：

- **可见性与契约**：出现在目标 profile 的 `tools/list` 中，调用返回结构符合契约。
- **成功场景 + 持久化副作用**：断言 SQLite 落库或控制文件写入与预期一致（使用确定性 mock 台词、图片、媒体和数据库输入）。
- **边界 / 非法输入失败场景**：空字段、越界时间区间或缺失前置条件返回规范业务错误，不产生脏写入。
- **越权拒绝场景**：在非授权 profile（如 `subtitle-workshop` 或无写入权限角色）下不可见且直接 `tools/call` 被拒绝。
- **日志卫生**：测试日志仅记录工具名、阶段、耗时和最终状态，不输出媒体绝对路径、Agent stderr 或敏感上下文。

## 会话与运行时隔离红线

- 主聊天与章节任务可共享运行时目录、模型发现、协议适配与通用连接实现，但绝不共享业务会话、提示词、聊天历史或工具权限。
- 每个章节任务 / attempt 使用独立会话与受信工具 scope，启动时冻结配置快照；运行中修改其他用途设置不得影响已启动任务。
- 未经并发通知、权限、取消、重连与上下文隔离验收，不得将主聊天、章节与模型发现合并到同一 engine 实例。

## 验收命令

```bash
cargo test -p dawnsight-mcp --lib
cargo test -p dawnsight-mcp --features test-support --test chapter_blackbox_stdio
cargo clippy -p dawnsight-core -p dawnsight-mcp --all-targets -- -D warnings
```
