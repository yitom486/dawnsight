# Changelog

## 0.6.0 — Alhazen 原生播放、连续画面预览与 AI 取证提速

- **原生播放**。播放、媒体探测、字幕提取和截帧改用 Alhazen，安装包不再捆绑 libmpv、FFmpeg 和 ffprobe。H.264 和 H.265 优先使用平台解码器，无法使用时可由内置 Rust 软件解码器接手。高分辨率视频的播放流畅度仍取决于设备和片源。
- **播放器布局**。可在观影、阅读和 AI 对话之间切换，宽窗口还能把视频、文稿和对话并排显示。新的时间轴集中展示章节、笔记和匹配的台词，点选结果即可跳转。
- **原片预览**。在支持画面下置的窗口播放本地视频时，悬停或拖动进度条可连续预览最多五张画面。默认只显示正片当前位置及以前的画面。预览不会增加已看记录。
- **AI 取证**。本地视频连续追问时可复用已核验的字幕。同一轮多批次截图只补取缺失的画面，相邻画面可继续解码。返回前重新核对文件版本和本轮权限。
- **MCP 格式变化**。截图支持 JPEG 和 PNG。授权主聊天发送本地片段并开启识图后，助手可请求无声 H.264 MP4。声音需单独请求 16 kHz 单声道 WAV。暂不提供 MP3 片段或 WebP 截图。
- **分发与升级**。从 0.5.5 升级沿用 SQLite 架构版本 12。Dawnsight 自有代码改用 [Apache-2.0](https://github.com/yitom486/dawnsight/blob/v0.6.0/LICENSE)，此前按 GPLv3 发布的版本沿用原许可。详见[第三方组件及源码入口](https://github.com/yitom486/dawnsight/blob/v0.6.0/THIRD_PARTY_NOTICES.md)。

## 0.5.5 — 原生 Rust Agent 引擎、安装包瘦身与视觉焕新

- **原生 Rust Agent 引擎**。移除外部 Bun `acp-engine` sidecar，改用进程内 Rust 引擎（`turnforge 0.1.8` + `acp-client 0.1.3` + `agentpools 0.2.0`）。引擎启动开销降至微秒级，不再额外常驻独立 JS 进程，并修复 `antigravity-cli`、`pi-native` 等内置运行时的方言与协议路由。
- **安装包瘦身**。去除 60–105 MiB 的 Bun sidecar 体积，优化 Linux 随包共享 FFmpeg 9.0.3 与单 SONAME `libmpv` 打包策略（`.deb` 降至约 44 MiB）。
- **AI 聊天交互与新图标**。升级 Montree Chat（`@yitom/chat-core` / `@yitom/chat-session` / `@yitom/chat-ui`）至 `0.5.1`，改进自适应流式吐字、气泡伸缩与滚动跟随；焕新 Dawnsight 极光深海圆润 `|▶` 全平台应用图标与标题栏 Logo。
- **升级提示**。从 0.5.4 升级沿用 SQLite 架构版本 12。从 0.5.1 或更早版本升级前请退出应用并备份媒体库。
- **分发与源码**。提供 [Dawnsight 源码](https://github.com/yitom486/dawnsight/tree/v0.5.5)、[GPLv3 许可](https://github.com/yitom486/dawnsight/blob/v0.5.5/LICENSE)和[第三方组件及其源码入口](https://github.com/yitom486/dawnsight/blob/v0.5.5/THIRD_PARTY_NOTICES.md)。

## 0.5.4 — 已看问答与会话控制

- **跨集查找**。提问时，已看范围内有原片证据的人物别名和剧情事实可帮助优先找到相关台词。同名有歧义或证据失效时不采用。手动台词搜索仍按原文匹配。
- **问答提速**。批量核验台词证据，优先查找相关上下文。连续提问时，符合条件的 Codex 连接可以复用，每次问答仍使用独立的临时会话。
- **聊天控制**。内置 TypeScript ACP Client 升级至 0.4.11。只有当前助手支持即时追加指令时，才在回答期间开放追加入口。工具审批仍沿用应用设置。
- **升级提示**。从 0.5.3 升级沿用 SQLite 架构版本 12。从 0.5.1 或更早版本升级前请退出应用并备份媒体库。
- **分发与源码**。提供 [Dawnsight 源码](https://github.com/yitom486/dawnsight/tree/v0.5.4)、[GPLv3 许可](https://github.com/yitom486/dawnsight/blob/v0.5.4/LICENSE)和[第三方组件及其源码入口](https://github.com/yitom486/dawnsight/blob/v0.5.4/THIRD_PARTY_NOTICES.md)。

## 0.5.3 — 多语言字幕与前集补录

- **选轨与解读**。可按语言选择本季字幕，查看轨道标题、强制字幕标记和首中尾原句。解读语言单独设置，默认简体中文，人名和引文保留字幕原文。
- **中断续做**。同一集的连续批次复用独立会话。引用或格式出错时最多追加两轮修复，可能产生额外费用。停止或退出后，以相同字幕、助手配置、型号和解读语言重新开始，可复用本机已核验的批次。
- **逐集审核**。开启后可核对带时间的原句，排除不准确的解读再入库。草稿不参与剧情检索，补录不改变实际观看记录。
- **升级提示**。从 0.5.2 升级沿用 SQLite 架构版本 12。从 0.5.1 或更早版本升级前请退出应用并备份媒体库。
- **分发与源码**。提供 [Dawnsight 源码](https://github.com/yitom486/dawnsight/tree/v0.5.3)、[GPLv3 许可](https://github.com/yitom486/dawnsight/blob/v0.5.3/LICENSE)和[第三方组件及其源码入口](https://github.com/yitom486/dawnsight/blob/v0.5.3/THIRD_PARTY_NOTICES.md)。

## 0.5.2 — 视频报告、剧情整理与主动陪看

- **升级前请退出应用并备份媒体库**。从 0.5.1 升级会将 SQLite 数据库从架构版本 11 升到 12。旧版无法直接打开升级后的数据库，回退时请恢复备份。
- **视频报告**。围绕字幕与时间轴分段分析，按需核对关键画面、补查声音。可以继续追问、扩展要点、核实外部资料，并导出 Markdown、TXT、HTML 或 PPTX。中断后可复用已完成的分析。
- **剧情档案与陪看**。补充人物关系的初始整理。启用自动整理和主动陪看后，助手按观看范围利用已看字幕，不会把整部剧当作已看。调用所选模型可能产生费用。
- **AI 对话**。接入 ACP Client 0.4.9 和 Montree Chat 0.5.0，改进工具审批、重试与用量显示。
- **分发与源码**。Linux 版改用源码构建的 FFmpeg。提供 [Dawnsight 源码](https://github.com/yitom486/dawnsight/tree/v0.5.2)、[GPLv3 许可](https://github.com/yitom486/dawnsight/blob/v0.5.2/LICENSE)和[第三方组件及其源码入口](https://github.com/yitom486/dawnsight/blob/v0.5.2/THIRD_PARTY_NOTICES.md)。

## 0.5.1 — 前集字幕库、画面核对与全屏 AI 侧栏

- **升级前请备份媒体库**。请先退出应用再备份。新版会将媒体库数据库升级到 SQLite 架构版本 11，旧版无法直接打开升级后的数据库。需要回退时请恢复升级前的备份。
- **本地字幕库**。看到第 7 集时，可在「剧情档案 → 字幕库」选择前 6 集和对应字幕轨，仅在本机保存和检索台词。支持跨行搜索、多关键词、展开上下文，还可联查人物别名和剧情标题。导入不会增加观看记录。
- **AI 补录前集**。可单独选择模型、剧集和字幕轨。确认分析后，所选集的完整台词会分批发给助手，可能产生费用。中断后已完成的集会保留。剧情解读可对照原句和时间核实。
- **画面核对**。可对照连续画面、查找本集较早的相似镜头。在「已看问答」中开启「本次允许 AI 查画面」后，助手可按需查看已看台词对应的画面。授权仅对当前问题生效。
- **全屏 AI 侧栏**。点击顶部星形按钮开关对话，拖动分隔条调节宽度。全屏与窗口模式分别记忆宽度，按 Esc 优先收起对话。

## 0.5.0 — 已看问答、跨集原片回看与剧情档案校对

- **已看问答**。本地视频开始记录实际播放区间。严格模式只提供提问位置之前完整看过的台词，二刷模式可查找已看过的后续片段。跳过的部分和单独的回看记录不会扩大正片观看范围。旧续播点无法还原历史观看区间。
- **从回答回看原片**。AI 解读可以逐段引用字幕。点击原句回看单段，也可以按引用顺序连续回看所选本地剧集，结束后返回正片。生成答案不会自动播放。手动拖动或切集后由你接管播放。
- **本地搜索和 AI 补查**。在已看范围内搜索原话、翻页和回看，无需调用 AI。使用 AI 问答时，助手可按需搜索首批候选以外的台词，查看同集连续观看区间内的上下文。
- **剧情档案**。可用已看的原句标记角色何时知情。加强同名人物消歧和用户校对保护，剧情更正或引用来源变化后重新核验旧回看链接。保留主聊天与章节分析共享的剧情记忆，个人笔记独立保存。
- **使用范围**。跨集回看需要可核验的本地剧集与文本字幕。普通聊天仍沿用原有的剧情范围设置，严格观看过滤适用于已看问答等明确选择该模式的入口。

## 0.4.10 — 剧情档案实时联动、历史会话恢复修复与边看边聊防剧透余量

- **剧情档案真实联动与体验优化**：修复「剧情档案」解析媒体索引参数顺序错误导致的剧集 ID 与 MCP 不一致问题，对齐整剧剧名与中文角色种子；主聊天落库（含长回答中途工具完成与回合结束）及章节生成提交后自动刷新档案；人物列表按线索丰富度优先排序，顶部四格统计支持点击跳转对应分类，展开人物卡片同时按别名匹配关系与经历。
- **历史对话与自动恢复修复**：修复 Windows 路径/URI 格式导致自有会话被过滤误杀的问题，确保活跃会话在历史列表可见；临时超时或占用不再抹除本地归属登记；自动恢复按主提示词契约版本兼容，小版本文案更新不再强行重置观剧长对话。
- **边看边聊防剧透余量**：将提问焦点时间与防剧透上限拆分，本集内默认提供 `+4 分钟` 向前余量（绝不跨集），统一覆盖字幕、剧情记忆、音视频截取与「剧情档案」。
- **工具调用透明化与发版流水线提速**：聊天工作记录展示具体底层操作与脱敏业务参数摘要（不再统称「正在分析该段内容」）；并行重构 Release 校验与三端打包流水线。

## 0.4.9 — ACP Client 0.4.7 与默认原生音视频分析

- 升级内置 `@yitom/acp-client` 与 `acp-engine` 侧车至 `0.4.7`，补齐 Codex 原生会话的 `inputModalities` 音频能力探测、`audioPromptSupport` 音频块转发以及 MCP 音视频返回的大体积 base64 遥测裁剪。
- 主聊天「原生音视频片段」设置改为默认开启并持久化保存，切换 Agent 不再自动重置，且连接后可直接调整（新对话或重连生效）；支持音频模态的模型（如 `gpt-6.3-astra` 与 Gemini）开箱即可通过 `dawnsight_capture_audio_clip` 直听原声，不支持的模型继续回退字幕与截图。

## 0.4.8 — 剧情档案、跨集记忆与音视频分析

- 左侧「章节」下方新增「剧情档案」。可按观看进度查看人物、关系、时间线和伏笔，点击证据跳播核对原片。支持确认、修正、删除和清理剧情记忆，个人笔记独立保存。
- 主聊天与章节分析可以按需记录和复用同一部剧的剧情线索，区分原片观察和 AI 推断。用户确认或编辑过的条目受到保护，后续自动写入不会覆盖这些修正。
- 新增跨集字幕全文检索和后台外挂字幕索引。即使还没有生成章节，也可以通过关键词、人物别名和前后台词追溯线索。
- 截图支持自适应画质、原图裁剪和批量采样。改进 Codex 与 Antigravity 的音视频片段交付，支持按客户端能力使用原生音频、视频或截帧。
- 改进 ChatGPT 与 Claude 的原生连接及 ACP 回退，修复跨工作区会话恢复、交错思考与计划导致的聊天消息显示问题。

## 0.4.7 — MCP 协议升级、Pi Code Mode 与会话视频授权

- **MCP `2026-07-28` 与本地视频片段协商**：stdio 工具服务端升级支持 MCP `2026-07-28`（兼容存量 `initialize` 客户端），实现快照单次读取、能力感知发现与逐请求权限校验；支持按 Agent 声明的原生视频能力裁剪受限本地 MP4 片段，未声明时自动回退 JPEG 关键帧。
- **Agent Code Mode 与会话视频授权**：主聊天会话支持向声明 PTC 能力的 Agent 协商开启 Code Mode；Agent 设置新增会话级视频片段授权选项（自动 / 允许 / 禁用，不跨重启或切换保存，章节分段任务保持禁用）。
- **内置引擎与后端升级**：内置 ACP Client 升级至 `0.4.6`（支持 Pi Code Mode、会话级 MCP 自动挂载与会话隔离），Rust 后台任务池切换至 crates.io 正式版 `agentpools` / `agentpools-acp-engine` `0.1.11`，并清理未使用的开发依赖。

## 0.4.6 — 应用内自动更新与增量更新

- 聊天组件更新至 Montree Chat `0.5.0`，改善流式回复尾部显示、多行 GenUI 解析和配额徽章状态。
- 内置 ACP Client 更新至 `0.4.5`，修复 OpenCode 额度查询选中失效凭据时的回退。
- **应用内自动更新**：启动后静默检查一次（标题栏非打扰提示，不遮挡原生视频画面），支持在「关于 Dawnsight」中手动检查、查看更新说明、实时查看下载进度并一键安装/重启。
- **跨平台 FastCDC `.blockmap` 增量更新**：新增 `dawnsight-updater` 与 `dawnsight-blockmap`，通过 HTTP Range 仅拉取变动数据块并复用本地基线，经 SHA-256 与官方 Ed25519 minisign 签名双重校验后安装；遇冷缓存、网络代理不支持 Range 或校验异常时自动回退全量下载。
- **三端增量打包适配**：Windows NSIS 改为非固实压缩模板并在首次手动安装时写入基线缓存；macOS 发布包改用确定性 `gtar` + `pigz -R` 重压并重签；Linux AppImage 直接复用当前运行镜像作为基线。

## 0.4.5 — 流式生成式 UI、影视原语与 ACP 引擎升级

### 聊天与影视生成式 UI

- 聊天组件升级至 `@yitom/*@0.3.3`，`AcpPanel` 会话状态迁移至 `@yitom/chat-session`，并修复流式回复闪烁问题。
- 开放正文内联流式 ```` ```gen-ui ```` 声明式交互卡片（含 31 种内置组件与 14 种零依赖 SVG 图表，如关系树 `Tree`、对照 `Compare`、四象限 `Matrix`、雷达/漏斗/热力/瀑布/矩形树图与端侧 0ms 判分 `Quiz`），保持内联无全屏门户以严格遵守原生视频画面边界。
- 新增影视专属宿主原语 **`VideoMoment`**（时间戳、台词摘录、安全剧照、防剧透遮罩与一键跳播/记笔记）和 **`FrameStrip`**（可点击跳播的关键镜头分镜条），并在复制助手回复时自动清理原始 JSONL 围栏。

### Agent 引擎与提示词

- 接入 `agentpools-acp-engine` 作为默认共享进程后端，支持模型思考档位配置。
- 消除系统提示词与分域 MCP 指令冲突，升级后通过编译期提示词指纹自动重置过期 ACP 会话，确保新规则即刻生效。

## 0.4.4 — 聊天体验、章节证据与 ACP 重连

### 聊天与视频阅读

- 统一消息列表、输入框、流式 Markdown 和聊天顶栏。任务进度、结构化回答、观剧流与提问使用一致的富卡片样式。
- 「本段总结」可以显示带字幕证据和时间引用的章节证据卡。点击有效引用可跳回对应的本地视频位置核对。
- 聊天组件更新至 Montree Chat `0.2.6`。章节证据卡支持在卡内切换为只看可跳转的引用。
- 可以直接问「这句台词在哪说过？」搜索当前选中的字幕，也可以按章节或时间范围整理台词证据。在线字幕可在文稿面板选中并缓存后使用。

### Agent 会话

- 聊天区可以填写、拒绝或取消 Agent 的表单提问。网址提问由用户点击后在系统浏览器打开。
- 运行时支持时，聊天顶栏显示额度，回答中途也可以补充文字指令来调整当前回复。聊天同时显示限流和重试状态。
- 内置 ACP 引擎更新至 `0.4.4`。Agent 掉线后会清理失效会话，重连时尝试续接原对话并明确提示恢复结果，避免自动重复提交失败的提问。

### 修复

- 修复切换设置后视频画面偶尔遮住界面的问题，并减少重复的窗口缩放刷新。
- 隐藏 Windows 上 ACP 引擎启动时弹出的控制台窗口。

## 0.4.3 — 修复安装版 AI 不可用，恢复 Linux 安装包

### 修复

- 修复 0.4.2 安装版找不到 acp-engine、AI 对话与章节分段无法启动的问题（开发运行不受影响）。
- 恢复 Linux 安装包：acp-engine 改放在 `/usr/share/dawnsight/`，AppImage 打包不再破坏它；CI 新增 Linux 打包检查，解包 AppImage 与 deb 确认 acp-engine 能启动。

### 升级

- 应用内没有自动更新，请从 [发布页](https://github.com/yitom486/dawnsight/releases) 下载 0.4.3 安装包覆盖安装，数据不受影响。

## 0.4.2 — 更名 Dawnsight、升级迁移与界面重做

### 更名与升级

- 产品由 Lumina 更名为 **Dawnsight**。从 Lumina 0.4.1 升级时，首次启动会自动把笔记、截图、AI 对话、章节、媒体库索引与各项设置复制到新位置，原数据保留不动；whisper 模型与 yt-dlp 改为移动，退回旧版需重新下载。
- Windows 安装包会替换已安装的 Lumina：自动更新时也会创建 Dawnsight 的开始菜单与桌面快捷方式，并静默卸载旧程序（不删除用户数据）。
- 安装包改由 [yitom486/dawnsight](https://github.com/yitom486/dawnsight/releases) 发布。从旧版“关于 → 下载更新”打开的原发布页会提示新的下载地址。

### 播放

- 画面内提示：暂停时显示播放图标，跳转、音量、静音、倍速、字幕与音轨切换时在画面顶部短暂提示，未打开文件时显示引导。
- 全屏控制条改为图标与中文文案，进度条加游标与底部柔和遮罩。
- 单击画面暂停/播放的等待从 0.5 秒缩短到最多 0.25 秒。
- 自绘统一标题栏；低频操作（日志目录、关于）收进“更多”菜单，标题栏与 AI 面板头更精简，连接状态只在一处提示。

### AI

- 聊天基于 assistant-ui 运行时重建，流式输出更平滑，工具过程展示更清晰，历史与会话续接更稳定。
- ACP 改为独立的 acp-engine 进程；模型发现隔离、按模型的思考档位，以及按用途（聊天、章节等）分别配置 Agent。
- 粗糙章节可用独立会话进行 AI 重新分段。

### 界面

- 共享组件迁移到 Base UI，文稿、笔记、章节、媒体库、在线媒体、字幕工坊与设置等工作区逐一精修，失败状态都有可见提示。

### 已知限制

- 本版本暂不提供 Linux 安装包：AppImage 打包时 linuxdeploy 会改写 bun 编译的 acp-engine 并使其失效，修复后随 0.4.3 提供。Linux 用户请继续使用 0.4.1。
- macOS 从 Lumina 升级后，数据会迁移，但界面设置需要重新配置。
- 通过 MSI 安装的 Lumina 不会被自动卸载，请在“设置 → 应用”中手动卸载（数据不受影响）。

## 0.4.1 — 三端发布与在线播放回归修复

- 修复 Linux/macOS Release 中 Windows 专用播放器辅助函数触发 `-D warnings` 构建失败的问题。
- 增加在线播放真实链路 E2E：验证 yt-dlp 解析、libmpv 打开在线流并推进播放位置。
- 发布流程先完成确定性 E2E 与在线播放 E2E，再并行构建 Windows、macOS、Linux；三端安装包、updater 签名和 `latest.json` 全部校验后才公开发布。

## 0.4.0 — 多智能体 ACP（切换隔离 + resume 优先 + SQLite 会话库）

### Agent 全家桶

- **9 画像可切换**：ChatGPT、Claude、Gemini、Copilot、OpenCode、Cursor、
  DeepSeek、agy、自定义；表头下拉切换，各家会话记忆独立保留。
- **显示名去技术化**：`Cursor CLI` → `Cursor` 等，与参考设计对齐。
- **旧 Antigravity 下线**：`agy_acp_server` 直连方案移除，由第三方桥
  `agy`（`bunx -y @yitom/agy-acp-map@latest`）接替。
- **适配器永远最新**：codex / deepseek / agy 三个 bunx 模板全部显式
  `@latest` 后缀（裸包名只按天复用缓存，曾卡在 1.7.0 的 5.6 时代目录）；
  同包任意版本都算默认形，老用户存量自动升级，不断 presets。

### 切换与续聊

- **切换优先 resume**：有合法 hint 必试 `session/resume`（不再看 Agent
  有没有官宣能力），失败才诚实 new；历史打开 resume→load 串行，失败说实话。
- **切换三清**：permission 弹窗、进度行、排队、proposal 记账、附件不再漏进新世界。
- **升级迁移**：删画像不毒化整单（后端容忍未知条目 + 前端持久化清洗）。

### SQLite 会话库

- **快照 + resume 钥匙入库**：`chat_snapshots((profile, session))` +
  `acp_session_hints`（Migration 4，替换式 upsert，只存 UI 文本不存工具结果）。
- **后台异步**：内存镜像 + 1500ms trailing 写穿，切换/重启读优先秒开；
  老 localStorage 一次性迁移后只读 SQLite。

### 测试

- **端到端锁死**：mock agent 全链路（切换 resume 成功/失败、历史
  resume+reload、隔离、清理）+ Rust fake 子进程（resume 成功/失败→new、
  未官宣也尝试）；前端 500+ 用例 + workspace 全绿。

## 0.3.0 — AI Video Reader（P6 阅读闭环 + P7 多模态）/ 下限补齐

### 应用图标

- 全套更换为新图标：深炭底 + 琥珀轨道环 + 发光核心（科技感，非传统播放器样式）。

### 近期修复与体验

- **在线 URL 不再污染本地状态**：播完在线视频后，“打开视频”文件框与媒体库
  跟随目录不再被 `https:\\…` 垃圾路径污染。
- **AI 分析松绑**：prompt 只保留时间引用铁律（`[mm:ss]` 必须来自工具实返），
  解读、动机分析、前后联系允许大胆展开，不再句句 hedging。
- **引用解析补齐**：支持模型实际输出的 `[11:27] – [12:04]` 双括号 range 形态。

### P6 阅读闭环

- **可控跟读**：跟随中 / 浏览中 / 关三态，默认开并记忆偏好；手动滚动与选字不再被抢回；滚动永不 seek。
- **引用契约**：结构化证据（媒体/起止/来源）+ 三级校验；`[mm:ss]` / `[第N集 · mm:ss]`
  保守解析（code 与链接内不链化）；不可验证只显示文本，绝不跳播；跨集 inline 确认切换。
- **快捷问**：文稿每句「问」（解释这一段）+ 章节行「总结本章」，预填可编辑草稿，
  锚点恒为所问时刻；回答规则要求 `[mm:ss]` 出处；任一 done 回答可内联确认存为批注。
- **系列阅读**：媒体库内继续阅读（首个未完成）/ 下一集 / 手动完成（不受播完清空影响）；
  跨集引用默认防剧透（只查当前及之前集）。
- **软分段**：容器章节优先；无章节有字幕按停顿机械分段（标非语义，无主题）。

### P7 多模态（Spike 先行，实现需另批）

- **多图链路 Spike**：15 帧 640px 约 143KB/1.8s；预算（15 帧/640px/4MB/14s 窗）；
  链路形状与 vision 门单测锁死。
- **关键帧选择**：场景切分 + 覆盖采样二合一，工具 `mode: scene` opt-in（缺省不变）。
- **音频信号**：静默区间 + 响度突增候选（无语义标签）；`lumina_get_audio_marks`。
- **帧引用**：批注可附单帧（持久化 + 缩略图 + 点击 seek + 删批注清文件）；
  导出保持时间 + 文字。

### 下限补齐

- **退出/异常兜底**：`StatusLine` 只展示业务中文（不再透出 `[code]` 枚举）；
  字幕切换失败写入状态行；去业务 `expect/unwrap`；shutdown 起止进日志。
- **资源自检**：新增 `media_tool_status`（永不报错，缺件即数据）；缺 ffprobe 时
  媒体信息区中文降级 + 重装指引；`NotConfigured` 三件套（ASR/ACP/yt-dlp）不阻断播放。
- **测试门**：CI/release 双门补 `cargo check`；oxlint 进门（`lint:all`）；
  mpv/ffmpeg 安装脚本抽 composite action；online E2E 可手动 dispatch；
  本地 `lint:ox / lint:all / check:rust` 与门一一对应。

### 打包/更新

- **resources 收敛**：主配置只留 `mpv/`；ffmpeg 走 `tauri.windows.conf.json`
  单文件映射（RFC 7396 union 合并实证）；mac/Linux 无 vendored 二进制，不打。
- **crash 日志导出**：daily rotation 文件日志（`{data}/lumina/logs`）+ panic hook；
  新增 `system_log_dir`；标题栏“打开日志目录”按钮。
- **updater 链路**：插件 + endpoints（lumina-app `latest.json`）+ 本地 keypair
  （私钥在仓库外，密码走 DPAPI 本地文件 + GitHub secrets）；v0.2.6 起三平台升级包
  签名随发，`latest.json` 由 release 流程按平台合并生成（含编码自检）。

## 0.2.6 — 修复版

### 修复

- **媒体分析组件未就绪**：将 `ffprobe.exe` / `ffmpeg` 打入安装包 resources，修复安装后「媒体分析组件未就绪」提示；路径查找优先 Tauri resource_dir，兼顾 Windows、macOS `.app` bundle 与 Linux。
- **发布仓库分离**：安装包自动上传至公开仓库 [lumina-app](https://github.com/yitom486/lumina-app/releases)，源码仓库已公开（同名 `lumina` 仓）。
- **updater 缺件补齐**：v0.2.6 首发时签名密钥缺失，仅有安装包；已补签三平台升级包（win-x64 NSIS、mac-arm64 tar.gz、linux-x64 AppImage）并发布合并版 `latest.json`，updater 链路闭环。

## 0.2.5 — Private Preview

### MCP / ACP

- **字幕窗口可指定时间点**：`lumina_get_transcript_window` 支持可选 `centerMs` / `atSec` 覆盖提问锚点，仍读取当前文件字幕；返回含 `anchorMs` 供 Agent 对照。
- **跨集字幕**：新增 `lumina_get_episode_transcript`，按 `season` / `episode` 读取同剧集其它分集字幕，可选 `centerMs` / `atSec`（默认该集起点）与 `subtitleChoiceId`。
- **工具时间基准统一**：字幕窗口、截图、跨集字幕与 `lumina_get_playback_context` 共用提问锚点；锚点在用户**开始输入**时冻结（10 秒无输入后重新锚定），发送时写入 snapshot，章节/笔记摘要亦按锚点重算。
- **ASR 导出外挂字幕**：按需转写成功后写入媒体同目录 `{stem}.asr.srt`，自动刷新字幕轨并选中，供播放器与 MCP 复用。
- **字幕翻译工作流**：文稿面板可选「翻译字幕」（字幕工坊独立模型 + 隔离会话，不与 AI 对话共用）；主聊天 Agent 不再暴露字幕制作 MCP 工具。
- **ASR 分范围转写**：`asr_transcribe` 支持可选 `range`（整片 / `window` / `chapter`）；章节结果写入 `{stem}.asr_ch{id}.srt`，cue 时间轴按媒体偏移回填。
- **ASR 可选本地模型**：`asr_status` 列出已放置的 `ggml-*.bin`；文稿面板可切换模型后按需转写（仍不预加载）。
- **ASR 一键下载（Windows）**：文稿面板可选 Tiny / Base / Small，下载引擎与模型到 `%APPDATA%\lumina\whisper\`；未配置时引导安装，无需手动找文件。
- **视频批注 + 台词引用**：笔记面板可手动/自动附带台词，文稿面板一键引用；导出为自选路径 `.md`，标题优先媒体库元数据（`# 剧名` / `## S01E01 — 分集标题` / `### 时间区间`），引用台词按行保留换行。
- **Agent 提议批注**：主聊天 MCP 工具 `lumina_propose_video_annotation` 生成批注提议（含引用台词预览），用户在 AI 对话区确认后才写入笔记库。
- **批注 `quoteHint` 模糊匹配**：工具参数不变；在播放点 ±60s 内支持标点/大小写归一、轻微错字、多行/分句 hint，失败仍回退最近 3 句。
- **AI 对话排队 / 插队**：回复进行中仍可输入；Enter 加入 FIFO 队列，Ctrl+Enter 或「插队」先 `session/cancel` 再优先发送；取消当前回合默认保留队列并继续发送下一条。

## 0.2.4 — Private Preview

### 修复

- **窗口无法关闭**：移除会拦截 Tauri 原生关闭请求的前端监听；在 Rust 原生窗口层显式处理关闭与 `Alt+F4`，确保应用最迟在 1.5 秒内退出。

## 0.2.3 — Private Preview

### 修复

- **Windows 终端闪窗**：spawn `ffmpeg` / `ffprobe` / `whisper-cli` / ACP 子进程时统一 `CREATE_NO_WINDOW`，浏览文稿、加载字幕、ASR 时不再弹出黑窗口。
- **文稿重复加载**：字幕列表与文稿查询加 `staleTime: Infinity`，避免窗口聚焦时重复提取内嵌字幕。

### 媒体库

- **默认跟随播放目录**：打开视频后自动将所在文件夹设为媒体库扫描根目录；仍可用「选择目录」固定其它路径，或用「跟随播放目录」恢复默认。

## 0.2.2 — Private Preview

### 播放器 / 构建

- **macOS / Linux 原生视频面**：AppKit NSView（macOS）与 X11 子窗口（Linux）作为 libmpv `wid`；Linux Wayland 会话暂不支持。
- **libmpv 运行时 bundle**：安装包将 `native/mpv/runtime/` 打入 resources；Windows delay-load + 预加载，Unix 优先加载 bundle 内 dylib/so。
- **Release / CI**：GitHub Actions 三端 matrix（Windows MSI/NSIS、macOS DMG、Linux AppImage/deb）。

### 已知边界

- Linux 需 X11 或 XWayland；Wayland 原生会话会提示暂不支持。
- macOS / Linux 暂无视频面点击/双击事件（Windows 已有）。
- ffmpeg / whisper 等非 Windows 安装包路径仍待完善；字幕与 ASR 在 macOS/Linux 上可能需另行配置。

## 0.2.1 — Private Preview

### 修复

- **Windows 安装包**：将 `libmpv-2.dll` 打入 bundle resources，启动时 delay-load 预加载，修复安装后「找不到 libmpv-2.dll」无法启动。

本项目当前为私有预览阶段。版本说明描述的是已实现能力，不承诺稳定 API、跨平台支持或公开分发。

## 0.2.0 — Private Preview

### 媒体库与元数据

- 实验性本地媒体库：目录守护扫描、`.lumina` 索引、待匹配分组与人工标题兜底。
- 可配置的 OpenAI-compatible 文件名解析与 TMDb 候选确认；模型密钥与 TMDb Token 可保存到 Windows Credential Manager。
- 「验证配置」：分别以最小请求验证模型服务与 TMDb Token，仅展示业务化结果。
- 智能匹配支持复用 ACP Agent profile 或专用直接 API；Agent 解析使用独立、工具禁用、短生命周期会话。
- 已确认的电影/剧集写入 `movie.json`、`series.json` 与分集 JSON；维基 W4 刷新、过期提示与中文对照。
- TMDb 刷新与分集元数据精简；维基容错与角色解析。

### ACP 对话与 MCP 工具

- MCP 按需上下文：快照瘦身、series 预热节流、5 个 Lumina MCP 工具（播放/媒体库/分集索引/字幕窗口/截图）。
- 修复 MCP 环境变量挂载、分集索引解析与媒体库路径统一。
- 对话体验：本地历史、新建会话、Composer 模型选择、Markdown 渲染、工具报错中文提示。
- Agent 提示词：工具慎用原则；剧情优先字幕窗口、画面细节再用截图。
- 助手回复合并：去除重复英译块、minimal 模式仅展示工具轨迹。
- ACP 回复分段：工具调用前 agent 正文不进入最终答案（对齐 Inkdown 只保留最后一段 agent 回复）；工具执行中隐藏答案气泡。

### 播放器

- **会话恢复**：关闭时保存上次视频、目录与进度；冷启动自动 reopen 并 **暂停** 在保存位置；文件对话框默认上次目录。

### 构建与质量

- Bun 前端 lint、Vitest 单测/UI 测试；Rust `cargo test --lib` 与 clippy。
- Windows x64 debug bundle：MSI 与 NSIS 安装器。

### 已知边界

- 当前正式支持目标为 Windows x64。
- libmpv 使用 native 子 HWND；控件须位于视频安全区或侧栏。
- 本版本不包含代码签名、自动更新服务或公开分发。

## 0.1.0 — Private Preview

### 主要功能

- Windows 原生 libmpv 播放面：播放、暂停、停止、seek、音量、倍速、全屏和播放列表。
- 同目录媒体列表、断点续播、媒体信息、音轨/字幕切换、外挂字幕与文本字幕文稿。
- 容器章节导航、时间戳笔记和 Markdown 导出。
- 可选本地 ASR：按需调用 whisper；未安装不会阻断播放。
- 可选 ACP 对话：按需启动 Agent，默认 Codex profile 通过 `bunx @agentclientprotocol/codex-acp` 适配；未配置不会阻断播放、字幕或笔记。
- ChatDock、播放器和侧栏的 native HWND/WebView 图层隔离；全屏状态与视频原生窗口边界同步。

### 构建与质量门槛

- Bun 前端 lint、Vitest 单测/UI 测试和生产构建。
- Rust 格式检查、库测试与 `clippy -D warnings`。
- Windows x64 debug bundle：MSI 与 NSIS 安装器。

### 已知边界

- 当前正式支持目标为 Windows x64。
- libmpv 使用 native 子 HWND，普通 HTML/CSS、Portal、Tooltip 或 Dialog 不能可靠覆盖正在播放的视频像素；控件必须位于视频安全区或布局侧栏。统一 GPU 合成属于路线图 Phase 8 的远期研究项。
- 本版本不包含代码签名、自动更新服务或公开分发。
