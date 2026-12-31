# 自由聊天 GenUI 验证

普通回答可按问题和用户要求自由组织，无需固定开头或卡片。需要交互内容时，助手可调用普通聊天专用的只读工具 `dawnsight_get_display_guide`。它只接受一个 `kind` 参数，返回对应的说明。查询本身不读取影片、不渲染卡片、不改变播放位置。普通文字回复无需这次工具调用。

| kind | 用途 |
| --- | --- |
| `cards` | [时间线、比较和测验等交互组件](../../crates/dawnsight-mcp/src/display_cards.md) |
| `replay` | [本集回看定位和台词引用](../../crates/dawnsight-mcp/src/display_replay.md)，仍须核对本轮证据，由用户点选播放 |
| `chapter_recap` | 用户明确要求的章节证据卡，沿用已有章节契约 |

桌面新建主聊天时，ACP 在首次自由提问中附上[简短提示](../../crates/dawnsight-mcp/src/chat_genui.md)。只给该会话的 Dawnsight MCP 子进程设置 `DAWNSIGHT_MCP_HOST_CHAT_DISPLAY=1`，握手省去重复提示，保留取证、权限和防剧透指引。独立 MCP 和请求恢复的会话在握手中保留简短提示。两种方式都不预先注入卡片模板。

后台按会话记录已送达的提示版本。旧会话在下次自由提问时收到更新，历史与标题不展示提示。快捷任务及校验重试不追加这段提示。章节生成、已看问答和字幕工坊仍使用各自的输出契约。

普通回答可以直接以时间戳或 Markdown 链接开头。时间戳需经过媒体校验才能跳转。用户提到 JSON 且助手以独立 JSON 代码块给出示例时，聊天界面可按代码展示通过检查的内容。示例中的操作字段不会触发播放。未识别的裸数据、工具错误和不完整的任务结果仍按原有业务规则处理。

## 交互卡片回归

桌面端和共享聊天包使用 Montree Chat 0.7.0 与 GenUI 0.1.9。普通聊天中的卡片在围栏闭合后应用展示修复，例如把 `doughnut` 识别为环形图。修复保留原始对话，不改写公式和操作。桌面端从 `@yitom/genui-react/styles.css` 引入 Tailwind 扫描路径。

在 `genUiCatalog.test.tsx` 中用合成数据验证以下行为。

- 流式生成中的视频卡片禁用跳播和记笔记。卡片完成后，用户点击才会触发操作。
- 公式除零时显示计算提示，失效的起点不提供跳播或记笔记。修改开关后本地恢复有效时间。明确指定的 0 毫秒仍可跳转到片头。
- 图表收到 600 项时提示原始输入为 600 项，保留 500 项，图中只统计前 40 项。
- 每组关键帧从前 12 项中展示有效内容。有省略时标明原始输入与实际展示数量。分别校验 `frames`、旧版 `items` 和同一卡片中的多组关键帧。

## 离线回归

```sh
node --test scripts/test-acp-genui.test.mjs scripts/test-acp-mcp-tool-priority.test.mjs
(cd apps/desktop && bun run test genUiCatalog.test.tsx ChatThread.test.tsx shortcutOutput.test.ts presentationPolicy.test.ts conversationPresentation.integration.test.tsx)
cargo test --locked -p dawnsight-app --lib acp::
cargo test --locked -p dawnsight-app --test native_acp_engine
cargo test --locked -p dawnsight-mcp --features test-support --test chapter_blackbox_stdio
```

Linux 桌面联测使用合成影片和本地模拟助手。前端生产构建和桌面调试构建完成后，在可用的桌面会话中运行 `python3 scripts/test-replay-desktop.py --visual-only`，检查首轮仅包含简短提示、普通文字可见、用户主动回看和返回。无参数运行同一脚本，检查带台词卡片的回看、取消与恢复历史。

## 真实模型抽查

此脚本需要另行提供兼容的 ACP sidecar 以及已配置的运行时。用 `DAWNSIGHT_ENGINE` 指向该可执行文件。桌面正常使用内置 Rust 引擎，无需 sidecar。命令使用临时工作区和虚构字幕，调用真实模型，可能消耗额度并在服务商侧留下测试会话。脚本不会读取本地聊天库。可用 `DAWNSIGHT_MCP_COMMAND` 指向当前构建的 MCP 可执行文件。

```powershell
cargo build --locked -p dawnsight-mcp --features test-support --bin dawnsight-mcp-stdio-test-server
$env:DAWNSIGHT_GENUI_E2E = "1"
bun run test:e2e:acp-genui antigravity-cli
bun run test:e2e:acp-genui codex-native
```

在同一新会话里，脚本模拟首轮引导，然后连续提问。只在第一轮附加规则。每个数组按命中数、样本数排列。

- `activation` 统计明确要求卡片或可点击回看的问题中实际出现围栏的次数。
- `validFormat` 检查已输出围栏的 JSONL 与根节点引用。真实组件渲染由前端测试验证。
- `correctComponent` 核对 Timeline、Compare 的结构，以及 VideoMoment 的时间和字幕原文。
- `overuse` 检查明确要求纯文字的短答是否仍包含卡片。

测试代理在 MCP 握手结果中附加一次随机校准码。`MCP server returned guidance` 表示服务端确实输出了规则，`probe confirmed` 表示模型回答中出现了校准码。未命中可能由客户端未转发或模型未遵循引起，不能单凭此项推断原因。此探针仅用于诊断，业务样例失败或握手缺少规则会使脚本以非零状态退出。

这是小样本行为检查。它不验证真实影片理解质量，不能用来估计所有用户的触发率。
