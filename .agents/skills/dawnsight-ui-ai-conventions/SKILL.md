---
name: dawnsight-ui-ai-conventions
description: Dawnsight 前端 UI 原语、主题变量、AI 富组件输出、章节分段交互与视觉参考约定。在修改 React UI、packages/ui、packages/chat-ui、AI 快捷任务、章节生成或 ACP 配置面板时使用。
---

# Dawnsight UI 与 AI 交互约定

## 1. 原语复用与依赖管理

- 通用交互优先检查 [`packages/ui`](../../../packages/ui/src) 与 shadcn/ui（Base UI primitives）官方 registry；有适用实现则复用并通过调用方 `className` 或薄适配层定制，不在 `apps/desktop/src/features/` 内重复造菜单、弹层、选择器、表单控件、焦点管理或键盘交互。
- **Vendor 原件只读**：`packages/ui` 内官方拷贝保持上游实现；定制仅允许调用方 `className`（经 `cn` 合并）或 app-side 转接组件。
- Base UI 组合使用 `render`，wrapper 必须透传 `ref`、ARIA props 和事件；浮层触发器的 `ref` 必须落到实际锚点元素。
- **Magic UI** 按具体产品场景选择性复制，不整库引入；加入前核对运行时依赖、语义 token、键盘/读屏可访问性与 `prefers-reduced-motion`。装饰动效不得成为播放、阅读或 AI 操作可用性的前提。
- 新增 UI 运行时依赖前先确认 workspace 共享包是否已提供；依赖声明在实际拥有原语实现的 package，不在 `apps/desktop` 与共享包重复声明。

## 2. 主题色与原生 HWND 边界

- 业务组件禁止硬编码十六进制、RGB 或命名色，必须使用语义 CSS 变量，且亮色与暗色两套 token 均需完整定义。媒体画面黑色仅作播放器 surface 特殊语义，不绕过主题变量。
- **`libmpv` HWND 与 WebView 必须并排布局**：文稿、笔记、章节、AI 面板、Base UI Portal 与动效均不得依赖覆盖 HWND 的透明 WebView 层，禁止 HTML `<video>` 或 canvas 逐帧拷贝。

## 3. 状态、Query 与错误展示

- Zustand 仅作为 Rust 权威播放状态的 UI 镜像，不本地猜测 `Playing`/`Paused`。
- 跨文件复用的 TanStack Query key 统一走 [`packages/query-keys`](../../../packages/query-keys/src) 或各 feature 的 `queries.ts` 工厂，不手写字符串字面量。
- UI 仅通过 `formatPlayerError` / `errorMessage` 展示 `{ code, message }` 中的 `message`，禁止渲染 `details`、写进 `title` 或拼接「详情：」。

## 4. AI 快捷任务、富输出与校验重试

- **版本化任务**：快捷 AI 操作（如 `chapter_recap.v1`、`chapter_outlook.v1`、`plot_summary.v1`、`question_candidates.v1`）只引用版本化任务 ID，不得将专有提示词散落在 React 组件字符串中。
- **受限富组件渲染**：结构化输出须经任务专属白名单适配器转为受限 `AssistantBlock`，再由 [`packages/chat-ui`](../../../packages/chat-ui/src) 渲染；禁止渲染任意 HTML/React、未经校验的组件名或直接把原始 JSON 交给渲染器。
- **增量校验重试**：AI 输出结构校验失败时，重试消息只能增量追加本次校验报告；同一校验错误最多重试 3 次，超限必须失败并保留业务原因。仅当会话因传输故障丢失时，允许使用完整 bootstrap prompt 恢复新会话。
- **配置入口独立**：AI/Agent 配置 UI 必须通过后端能力入口获取运行时配置，不依赖主聊天面板挂载或已有会话，也不得隐式关闭、恢复或改写主聊天。
- **章节策略**：只允许容器/在线真实章节与用户主动触发的 AI 语义分段（结合字幕与按需截帧）；禁止新增或扩展 soft/机械分段，不在打开视频时静默启动 Agent。

## 5. 视觉参考与交互基线

设计方向为深蓝石墨背景、蓝青色 AI 状态光感、橙色播放操作强调。详细布局与交互基线见 [`ui/README.md`](../../../ui/README.md) 与以下参考图：

- [`ui/dawnsight-desktop-overview-reference.png`](../../../ui/dawnsight-desktop-overview-reference.png) — 主界面概览
- [`ui/dawnsight-transcript-reading-reference.png`](../../../ui/dawnsight-transcript-reading-reference.png) — 文稿阅读工作区
- [`ui/dawnsight-notes-workspace-reference.png`](../../../ui/dawnsight-notes-workspace-reference.png) — 时间戳笔记工作区
- [`ui/dawnsight-settings-workspace-reference.png`](../../../ui/dawnsight-settings-workspace-reference.png) — 设置与资源管理
- [`ui/dawnsight-general-chat-rich-output-reference.png`](../../../ui/dawnsight-general-chat-rich-output-reference.png) — 通用聊天与富输出
- [`ui/dawnsight-ai-watch-feed-reference.png`](../../../ui/dawnsight-ai-watch-feed-reference.png) — AI 观剧流与自由聊天 Tab
- [`ui/dawnsight-chapter-generation-reference.png`](../../../ui/dawnsight-chapter-generation-reference.png) — 无章节视频工作区
- [`ui/dawnsight-ai-automation-settings-reference.png`](../../../ui/dawnsight-ai-automation-settings-reference.png) — AI 与自动化设置
