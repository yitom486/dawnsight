# ARCHITECTURE

## 0.6.1 候选版架构

Workspace 布局（`apps/desktop` + `packages/*` + `crates/*`）：
- `apps/desktop/`：Tauri 2 桌面应用壳（React 前端 + `src-tauri` 原生窗口 / 命令胶水）
- `packages/*`：前端共享工作区包（`contracts`、`query-keys`、`ui`、`player-ui`、`transcript-ui`、`chat-ui`）
- `crates/*`：Rust 领域库（`core`、`player`、`media`、`subtitle`、`asr`、`library`、`notes`、`ytdl`、`ai`、`mcp`、`updater`）

```
React
  → Tauri Command / Channel
    → Rust Application Layer
      → PlayerService → Alhazen → AlhazenFrameSource → UnderlaySurface (wgpu)
      → MediaInspector / SubtitleService → Alhazen
      → ACP (turnforge) → Agent → Dawnsight MCP (stdio)
```

React 负责布局、控制和状态展示。Rust 负责原生窗口、解码器、GPU 资源与 Agent 生命周期。React 不持有原生句柄或 FFI 指针。

- [PlayerService](crates/dawnsight-player/src/service.rs) 通过 [Alhazen 后端](crates/dawnsight-player/src/alhazen_backend.rs) 播放。H.264 和 H.265 优先使用平台解码器，缺少可用解码器时可回退到 Rust 软件解码。
- Tauri 的 [AppState](apps/desktop/src-tauri/src/state/app_state.rs) 持有播放服务和桌面显示表面。[原生呈现层](apps/desktop/src-tauri/src/player/underlay/mod.rs) 接收解码画面，按前端提供的视频矩形绘制。支持画面下置的平台允许在画面上显示控制栏，X11 子窗口模式保留独立控制区。
- [进度条与章节预览](apps/desktop/src-tauri/src/commands/player/preview.rs) 和 [MCP 截图](crates/dawnsight-mcp/src/tools/stills/history.rs) 各自按需读取本地媒体，不移动正片播放位置。两者分别核验媒体版本和请求范围，互不共享缓存。
- [进程内 ACP 引擎](apps/desktop/src-tauri/src/acp/native_engine/mod.rs) 按需连接助手。主聊天、章节和已看问答分别校验会话与工具权限。详见 [MCP 并行执行与复用边界](docs/tools/02-mcp-parallel-tool-execution.md)。
- [主聊天](apps/desktop/src-tauri/src/acp/main_chats.rs)按助手隔离。单独开启的[本片陪看](apps/desktop/src/features/story/companion.ts)独立计次，播放器隐藏时暂停发起自动提醒。
- [录音](apps/desktop/src-tauri/src/commands/voice.rs)由 Rust 按需采集。本地转写只回填草稿，选择原声时可在[输入框](apps/desktop/src/features/acp/components/VoiceComposer.tsx)临时试听 WAV，用户确认后才交给当前支持音频的会话。试听不占用正片播放器。

构建和验证参见 [Alhazen 播放内核](README.md#alhazen-播放内核) 和 [CI 检查脚本](scripts/test-alhazen.mjs)。候选版安装包不再捆绑 libmpv、FFmpeg 或 ffprobe。

## 历史架构与验收记录

以下内容保留各阶段的实现和验证背景。旧的 libmpv、FFmpeg 和 ACP 边车配置仅适用于对应的历史版本。

### Domain (M3)

- `PlayerState`: Idle | Loading | Ready | Playing | Paused | Ended | Error
- `PlayerError`: `{ code, message, details? }`
- `PlayerService` + Commands（含 `player_set_surface_bounds`）

### Playback control (M6)

- Commands：`open` / `play` / `pause` / `stop` / `seek` / `set_volume` / `set_rate`
- `player_subscribe(onEvent)`：前端传入 Tauri `Channel<PlayerEvent>`
- 后台 ticker ~200ms 推送 `PositionChanged`（禁止 React 10ms invoke 轮询）
- 事件：`StateChanged` / `PositionChanged` / `DurationChanged` / `FileLoaded` / `Ended` / `Error`
- 换文件：同一 mpv 实例上 stop → loadfile，不创建第二后端

### libmpv (M4)

- Crate：`libmpv2` 6.x；本地 `apps/desktop/src-tauri/native/mpv/`
- `build.rs` 链接 libmpv；Windows delay-load `libmpv-2.dll`；Unix 优先 `apps/desktop/src-tauri/native/mpv/runtime/` 或 pkg-config
- 安装包 resources：`apps/desktop/src-tauri/native/mpv/runtime/` → `mpv/`（`apps/desktop/src-tauri/tauri.conf.json`）；
  FFmpeg/ffprobe 由 `tauri.windows.conf.json`、`tauri.macos.conf.json`、
  `tauri.linux.conf.json` 映射到 `resources/ffmpeg/`

### Native surface (M5) — platform matrix (H-P1-4)

**方案：平台子 surface + libmpv `wid`（禁止 HTML `<video>`）**

| 平台 | 父 handle | 子 surface | 点击/双击 | Wayland/特殊行为 |
|------|-----------|------------|-----------|------------------|
| Windows | WebView 父 `HWND` | `DawnsightMpvSurface` 子 HWND | 有（→ `SurfaceClick/DoubleClick`） | 主力冒烟平台 |
| macOS | AppKit `NSView` | 子 `NSView` | 无（已知 gap，未实现） | Y 轴翻转对齐 WebView |
| Linux | X11 父 window | `XCreateSimpleWindow` 子窗口 | 无（已知 gap，未实现） | Wayland 句柄 → `NativeWindowError` 明错并 fail-fast（`window/linux.rs`），绝不静默黑屏 |

1. setup：`ensure_libmpv_loaded` → `parent_handle_from_webview` → `VideoSurface::create` → `attach_backend_with_wid`
2. 前端 `player_set_surface_bounds` 量视频矩形（含 DPI scale）；子 surface 仅覆盖该区域
3. Windows：`SetWindowPos(HWND_TOP)` 盖在 WebView 之上，底部 HTML 控件不被遮挡
4. `LibMpvPlayer::initialize_with_wid`；`hwdec=auto`（失败则软件解码）
5. `player_open` → `loadfile` 真实本地文件

### Codec / subtitle matrix (H-P1-4)

| 轴 | 自动化覆盖 | 手工冒烟 |
|----|-----------|----------|
| H.264 / HEVC / AV1 探测 | `media::ffprobe::codec_matrix_probes_h264_hevc_av1`（现生成 64px fixture → `MediaInspector`；无 ffmpeg 的机器 SKIP） | 播放各 1 个真实文件（见下表） |
| SRT / ASS / VTT 解析 | `subtitle::parse` 单测（srt/ass/vtt + 空内容中文错） | 文稿高亮 + 点击 seek |
| 位图字幕 | `subtitle::extract` 编解码检测单测（上画面，不做文稿） | 上画面确认 |

播放本身不分编解码：三者共用同一 `loadfile` 路径，mpv 负责解码。

### Playback baseline (H-P1-5, half of Phase 8.0)

headless `vo=null` 真解码基线，唯一用途：日后 `CompositedGpu` 与 `WindowedHwnd`
同条件对比。只看同机同媒体，跨机器数字无意义。

```powershell
cd apps/desktop/src-tauri
# 默认现生成 1080p60/10s（含音频）；自带文件则设 DAWNSIGHT_BASELINE_MEDIA
cargo test --lib baseline_local_playback -- --ignored --nocapture
$env:DAWNSIGHT_BASELINE_MEDIA = "D:\clips\movie4k60.mp4"
$env:DAWNSIGHT_BASELINE_OUT = "$env:TEMP\dawnsight-baseline.json"
cargo test --lib baseline_local_playback -- --ignored --nocapture
```

报告字段：媒体（分辨率/编码/时长）+ `hwdec` 上下文 + demux 就绪 + 首帧
（`time-pos>0`）+ 稳态推进率 + 三点 seek 延迟 + 解码/vo 丢帧 + avsync。

CPU/GPU 留手工：播放同一媒体同一窗口状态，任务管理器（Win）/
活动监视器（mac）记录进程 CPU 与 GPU 引擎占用，和 JSON 报告放一起。
跨平台 OS 计数器代码刻意不写（见 H-P1-5 L2）。

2026-09-06 本机基线（Win x64，生成 1080p60 H.264/10s）：hwdec `d3d11va-copy`，
demux 368ms，首帧 884ms，稳态 5000/5000ms，三点 seek 6/53/1ms，丢帧 0，avsync 0。

### Manual smoke checklist

- [x] Windows（2026-09-06，0.3.0 debug MSI 解包运行）：安装布局含 `mpv/libmpv-2.dll` +
  `ffmpeg/{ffmpeg,ffprobe}.exe`；冷启动 25s 无 ERROR；会话恢复自动播真实 1080p H.264
 （start-file/file-loaded/playback-restart）；`%APPDATA%/dawnsight/logs` 落盘正常
- [ ] Windows：HEVC / AV1 各打开 1 个 → 首帧 + 10s 播放 + seek 2 次（需人眼）
- [ ] Windows：SRT / ASS / VTT 文稿 + 点击 seek；位图轨上画面
- [ ] Windows：视频面单击暂停/双击全屏
- [ ] macOS：NSView 打开 + seek；记录点击缺失影响
- [ ] Linux X11：打开 + seek；Wayland 会话启动即得中文明错（非黑屏）
- [ ] macOS/Linux：安装包内 `resources/ffmpeg/{ffmpeg,ffprobe}` 可执行，系统 PATH 为空仍可媒体探测与字幕抽取
- [ ] 缺 ffprobe 安装包：媒体信息区中文降级 + hint（`MediaInfoPanel.test.tsx` 已锁 UI）

### Frontend (M7)

```
apps/desktop/src/
  App.tsx                 # 组装壳，无业务细节
  layouts/AppShell.tsx    # 标题栏 + 主列
  features/player/        # 播放器特性模块
    types.ts / api.ts / store.ts
    hooks/                # Channel 订阅、surface bounds
    components/           # VideoSurface、PlayerBar、控件
  packages/ui/            # shared shadcn / Base UI primitives
  lib/                    # format 等纯工具
```

Zustand 只镜像 Rust；actions 一律走 Tauri Command；时间轴走 Channel。

### Hardening (M8)

- open 前校验路径（空 / 不存在 / 非文件 / 空文件）→ `LoadError` / `UnsupportedMedia`
- `loadfile` 失败按文案分类为 Load / Unsupported
- 退出：`mark_shutdown` → drop Channel → `PlayerService::shutdown`（drop mpv）→ `VideoSurface::Drop`（DestroyWindow）
- 业务代码无 `unwrap`/`expect`；`bun run lint:all` = contracts + `tsc --noEmit` + `oxlint`

### Media inspection (Phase 2)

```
media_inspect(path) → MediaInspector → ffprobe (apps/desktop/src-tauri/native/ffmpeg/) → MediaInfo
```

- 与 Player / libmpv 解耦；只读探测，不转码
- 前端 `features/media` + TanStack Query；打开文件后底部面板展示

### Subtitle / Transcript (Phase 3)

```
subtitle_list_tracks / subtitle_load_transcript
  → SubtitleService → ffmpeg 抽出 → SRT/ASS/VTT 解析 → Transcript
```

- 字幕下拉：内嵌轨 + 同名/同 stem 外挂（`video.srt`、`video.en.srt`）自动发现
- 用户只做选择题；位图轨可上画面，文稿需文本或按需 ASR
- 文稿：当前句高亮、点击 seek

### ASR (Phase 4, on-demand)

```
asr_transcribe(path)  // only when user clicks
  → ffmpeg wav 16k mono
  → whisper-cli (apps/desktop/src-tauri/native/whisper/, optional)
  → Transcript
```

- 启动 / Open **不**加载模型
- 未放置 whisper-cli 时返回 `NotConfigured`，不影响播放

### ACP Chat (Phase 5)

```
App (parallel)
  ├─ playback column + sidebar (列表/文稿/笔记/章节)
  └─ ChatDock (fixed overlay, long-lived)
       └─ AcpPanel → Tauri acp_* → AcpService → Agent stdio
```

- 入口：标题栏 / 全屏浮层 **★ + 聊天** 按钮（`ChatToggleButton`）
- **不在 sidebar tab 内**；首次打开后 `chatMounted` 直至退出应用
- `chatOpen` 仅控制显隐；全屏、切 sidebar tab 不 unmount
- 按需 `acp_connect` / `acp_prompt`；禁止启动预连

