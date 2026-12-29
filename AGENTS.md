# Dawnsight — Agent Guide

AI Video Reader 桌面应用（Monorepo 目标架构迁移与 Online Source 收敛进行中，严格沿既定目标架构与迁移顺序推进，不自创替代组织模式）。

完整路线见 [ROADMAP.md](ROADMAP.md)；本地执行计划与状态在 `.plan/`（不入库）。完成可检查点后须同步更新对应 `.plan/` 文档 `status` 与 `.plan/STATUS.md`。编码前须遵守本文与 [`.cursor/rules/`](.cursor/rules/errors.mdc)。

## 下一步产品重点（Phase 6–7）

- 开始 AI 播放器相关任务前，先读 [AI 原生播放器计划](docs/ai-native-video-player.md)。优先推进原片回答、实际观看记录与防剧透、可核验的剧情档案。后续按依赖推进语义时间轴、可交互 GenUI、用户主动开启的陪看、多模态搜索与个人视频知识库。
- 第一批先做 **本地同集证据校验**，用确定性夹具证明错集、越界、失效和未授权引用不会进入播放队列。再做用户点选后的多段回看、取消与返回。跨集连播等观看区间与剧集身份校验通过后再开放。
- 区分提问锚点、证据区间与点击回看时的返回点。生成回答不自动播放，回看不覆盖正片续播进度，用户手动切集或拖动后不得强制跳回。
- 该计划细化产品优先级，不改变下述迁移约束、版本纪律和原生播放边界。具体批次的执行提示词、验收结果和状态继续写入本地 `.plan/`。

## 当前迁移约束

- 架构唯一依据为 `.plan/L0-monorepo-target-architecture.md` 与 `.plan/L1-monorepo-migration.md`；L2 任务只细化、不替换它们。
- M0–M10 完成不代表整体迁移结束（总体状态仍为 `doing`）；不得为目录对称强行移动跨域编排、Tauri/native、libmpv、IPC 或真实桌面状态，暂缓项须在 `.plan/` 写明原因与下一步。
- 每个迁移批次须先落盘可复制执行提示词与验收标准，通过门禁后再提交；不做无计划的大范围重构。

## 发版验收与版本纪律

- 从已发布版本按路线图顺序递增。确定候选版本后，所有修复与重验继续使用同一版本号。
- **macOS 不阻塞发版。** 三平台可并行构建。若 macOS 无可用运行器、排队被取消、仅该平台的验证或打包失败，或 Windows 和 Linux 就绪时仍无通过验收的 macOS 包，直接放弃本次 macOS 版本，不等待、不重跑。常规 CI 也不为缺少 macOS 运行器反复排队。
- 正式发版前如需验证候选包，手动运行 `release.yml`，留空 `tag` 且不勾选预热。打标签时优先复用同仓同一提交仍有效的已验签候选包，重新核对签名和分块索引。普通推送不预热发布缓存。
- `release-macos.yml` 独立运行。如需 Mac 候选包，在试打包时对同一提交并行启动一次。正式流程在 Windows 和 Linux 验收完成时只查询一次同一提交的可用 Mac 包，复用候选时不再启动 Mac 编译。缺包或校验失败时在发布说明中写明，主仓和旧仓的更新清单只列本次实际发布的平台，不得将旧 Mac 包标为新版或将失败记为通过。
- 共享检查或本次要发布的平台出现测试、CI 或打包失败时，暂停发布，修复根因后重新运行受影响的检查。运行器或网络临时故障重跑同一提交。禁止因检查失败跳号、跳过适用检查或放宽断言。
- 在准备发布的候选提交通过适用门禁后再打正式标签。公开发布前核对安装包、签名与更新器元数据。

## Tech Stack & Architecture

- **栈**：Tauri 2 · Rust workspace (`crates/*` + `apps/desktop/src-tauri`) · React + TypeScript + Vite · bun（**仅开发/CI**，终端用户安装包不依赖 bun/Node）· Tailwind CSS + shadcn/ui (Base UI) · Zustand · TanStack Query · `libmpv2` · `HasWindowHandle` · 本地 `ffprobe`/`ffmpeg`（`native/ffmpeg/`）· 按需 `whisper-cli`（`native/whisper/`）· 按需 **ACP Client**。
- **硬边界**：禁止 HTML `<video>`、canvas 逐帧复制或覆盖 libmpv HWND 的透明 WebView 层；React 不得知道 mpv handle、native window handle、FFI pointer 或 libmpv / whisper / ACP 子进程生命周期。

```text
React → Tauri Command / Channel → PlayerService → LibMpvPlayer → libmpv
                              → MediaInspector → ffprobe（含 chapters）
                              → SubtitleService → ffmpeg + parse
                              → AsrService（按需）→ whisper-cli
                              → AcpService（按需）→ ACP stdio JSON-RPC (default: codex-acp)
                              → NoteService → 本地 JSON + Markdown 导出
```

## ACP 分层与会话隔离

| 层 | 角色 | Dawnsight 约束 |
|---|---|---|
| **ACP** | stdio JSON-RPC 开放协议 | **产品稳定边界**（仅做 Client） |
| **codex-acp** | 默认适配器命令 | 启动封装，非领域逻辑 |
| **Codex App Server** | Codex harness 引擎 | 仅 Codex profile 内部使用，不当主协议 |
| **模型 API** | Responses API 为主 | 经 Codex `config.toml` 配置，非任意 Chat URL |

- **换模型 ≠ 换 Agent**：Codex 内切 provider；换 Claude 等 = 换 ACP Agent 进程（profile）。
- **共享运行时，隔离业务会话**：主聊天、章节 Agent 与模型/配置发现可共享运行时目录与协议连接实现，但绝不共享业务会话、提示词、历史记录或工具权限。配置 UI 通过后端能力入口获取配置，不依赖主聊天挂载；任务启动时冻结配置快照；未经并发通知、权限、取消、重连与隔离验收，不合并独立 engine 实例（见 `.plan/L2-agent-runtime-sharing-session-isolation.md`）。

## 不可妥协的工程红线

- **错误隔离**（详见 [`.cursor/rules/errors.mdc`](.cursor/rules/errors.mdc)）：隐藏实现而非翻译。统一 `{ code, message, details? }`；底层失败在域构造函数映射为固定中文业务 `message`，工具名/stderr/serde/路径只进 `details` 与 `tracing` 日志；UI 仅通过 `formatPlayerError` / `errorMessage` 展示 `message`，禁止渲染 `details` 或拼接「详情：」。
- **代码纪律**：业务代码禁止 `unwrap()` / `expect()`；日志用 `tracing` 且不刷 position；跨文件 TanStack Query key 走 `packages/query-keys` 或 feature `queries.ts` 工厂；优先级：`可运行 > 架构清晰 > 代码简洁 > UI 美观`。
- **按需模块**：ASR（Phase 4）与 ACP（Phase 5，默认 `codex`，可配 `claude` / `custom`）均按用户主动操作按需 spawn，打开应用或视频时不预连/预热；未配置返回 `NotConfigured`，播放/字幕/笔记始终可用。
- **笔记与章节**：笔记与 AI 解耦；章节只允许容器/在线真实章节与用户主动触发的 AI 语义分段（结合台词与按需截帧），不再新增或扩展 soft/机械分段。

## 项目 Skills 与常用门禁

细节流程已封装在 `.agents/skills/`，按场景按需加载：

| 场景 | Project Skill |
|---|---|
| 提交代码、PR 验证、CI 门禁、Windows 播放夹具排查 | [verify-dawnsight](.agents/skills/verify-dawnsight/SKILL.md) |
| 新增/修改 MCP 工具、策略权限、stdio 黑盒测试 | [dawnsight-mcp-tool](.agents/skills/dawnsight-mcp-tool/SKILL.md) |
| UI 原语/Magic UI、主题变量、AI 富组件、校验重试与视觉参考 | [dawnsight-ui-ai-conventions](.agents/skills/dawnsight-ui-ai-conventions/SKILL.md) |

日常快速检查：

```bash
bun run lint:all && bun run test
cargo fmt --all --check && cargo test --workspace --lib
cargo test -p dawnsight-mcp --features test-support --test chapter_blackbox_stdio
cargo clippy --workspace --all-targets -- -D warnings
```
