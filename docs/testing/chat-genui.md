# 自由聊天 GenUI 验证

新建桌面主聊天时，ACP 在首次自由提问中附上[显示规则与 JSONL 示例](../../crates/dawnsight-mcp/src/chat_genui.md)，并只给该会话的 Dawnsight MCP 子进程设置 `DAWNSIGHT_MCP_HOST_CHAT_DISPLAY=1`。握手省去这段重复说明，工具、安全及章节卡的指引照常下发。独立 MCP 和请求恢复的会话保留完整握手，避免依赖可能已经压缩的旧历史。

后台按会话记录成功发送的显示版本。更新规则会改变版本，已恢复的会话也会在下一次自由聊天时收到新规则。快捷任务及校验重试不追加这段提示。

## 离线回归

```sh
node --test scripts/test-acp-genui.test.mjs scripts/test-acp-mcp-tool-priority.test.mjs
bun run test genUiCatalog.test.tsx
cargo test -p dawnsight-app --lib acp::
cargo test -p dawnsight-mcp --features test-support --test chapter_blackbox_stdio
```

## 真实模型抽查

需要已配置的 ACP 运行时。命令使用临时工作区和虚构字幕，调用真实模型，可能消耗额度并在服务商侧留下测试会话。脚本不会读取本地聊天库。可用 `DAWNSIGHT_ENGINE` 和 `DAWNSIGHT_MCP_COMMAND` 指向现有 sidecar 和当前构建的 MCP 可执行文件。

```powershell
node scripts/build-acp-engine.mjs
cargo build --locked -p dawnsight-mcp --features test-support --bin dawnsight-mcp-stdio-test-server
$env:DAWNSIGHT_GENUI_E2E = "1"
bun run test:e2e:acp-genui antigravity-cli
bun run test:e2e:acp-genui codex-native
```

在同一新会话里，脚本模拟首轮引导，然后连续提问。只在第一轮附加规则。每个数组按命中数、样本数排列。

- `activation` 统计适合卡片的问题中实际出现围栏的次数。
- `validFormat` 检查已输出围栏的 JSONL 与根节点引用。真实组件渲染由前端测试验证。
- `correctComponent` 核对 Timeline、Compare 的结构，以及 VideoMoment 的时间和字幕原文。
- `overuse` 检查明确要求纯文字的短答是否仍包含卡片。

测试代理在 MCP 握手结果中附加一次随机校准码。`MCP server returned guidance` 表示服务端确实输出了规则，`probe confirmed` 表示模型回答中出现了校准码。未命中可能由客户端未转发或模型未遵循引起，不能单凭此项推断原因。此探针仅用于诊断，业务样例失败或握手缺少规则会使脚本以非零状态退出。

这是小样本行为检查。它不验证真实影片理解质量，不能用来估计所有用户的触发率。
