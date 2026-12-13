# dawnsight-mcp

`dawnsight-mcp` 是 Dawnsight 的 Model Context Protocol（MCP）服务器端领域实现库。它将 Dawnsight 的播放状态、字幕文稿、媒体库元数据、视频帧捕获和批注建议封装为标准的 MCP 规范工具集，通过 stdio 子命令暴露给外部 Agent，并内置了精细的基于场景的工具策略控制（Tool Policy）。

---

## 1. 模块定位与职责

在 Dawnsight 架构中，`dawnsight-mcp` 是连接智能体与播放器上下文的**能力提供者（Tool Provider）**：

```text
[外部 Agent 进程] (如 Codex / Claude Code)
        │
        │ (通过 stdio 遵循 MCP 规范)
        ▼
   [dawnsight-mcp] (以 --dawnsight-mcp 子命令形式作为独立进程运行)
        │
        ├─► [policy] (二次拦截校验，按 Profile 限制工具可见性)
        ├─► [snapshot] (读取 .dawnsight/agent-context.json 只读快照)
        │
        ├───────────────────────┬────────────────────────┐
        ▼                       ▼                        ▼
 [dawnsight-player/media]    [dawnsight-subtitle]        [dawnsight-library]
 (播放快照、截图抓取)      (分窗返回文稿台词)        (剧集世界观背景查询)
```

- **职责**：
  - MCP stdio 服务端运行（`server`）：使用 MCP `2026-07-28` 的逐请求元数据，支持 `server/discover` 和直接 `tools/list`、`tools/call`，旧客户端仍可用 `initialize` 协商 `2024-11-05`；只读工具经有界 worker 并行执行，写入工具保持独占。
  - 单一无锁只读快照机制（`snapshot`）：通过 `.dawnsight/agent-context.json` 快照解耦主进程与 MCP 子进程，避免跨进程死锁与状态竞态。
  - 提供 10 个标准的 Agent 工具（对应 `dawnsight-core::tool_contract` 中的规范）：
    1. `dawnsight_get_playback_context`：查询快照锚点（进度/时长）与本集剧情 `currentEpisode`。
    2. `dawnsight_get_library_context`：查询当前媒体所属剧集/电影的元数据信息。
    3. `dawnsight_get_episode_index`：查询当前剧集所在季度的所有分集列表。
    4. `dawnsight_get_transcript_window`：按时间窗口滑动拉取当前播放点附近的字幕台词。
    - `dawnsight_search_transcript`：对当前视频已选字幕按原词检索（单条字幕、忽略大小写），分批返回原文、前后行和可引用时间点。
    - `dawnsight_collect_chapter_evidence`：读取当前播放位置所在的内嵌/在线章节（或传当前媒体的 `chapterId`，或同时传 `startMs`、`endMs`）。用 `throughMs` 截止到已看位置，并用 `nextOffset` 分页。只读，不发布或写入章节；保留原始毫秒时间。仅本地识图会话可能获得截图候选时间，真正截图走现有工具。
    5. `dawnsight_get_episode_transcript`：读取指定单集的完整台词文稿。
    6. `dawnsight_get_audio_marks`：获取当前视频的音频能量与静音区间。
    7. `dawnsight_get_subtitle_cues`：结构化获取字幕行（支持按区间范围过滤）。
    8. `dawnsight_write_subtitle_track`：允许 Agent 写入或导出校对后的字幕轨。
    9. `dawnsight_capture_frames`：按时间戳、时间窗口或场景切换采集画面，支持局部裁剪与多档画质。
    10. `dawnsight_propose_video_annotation`：向用户提出视频笔记标注建议。
  - 双重拦截与最小权限策略（`policy`）：确保 `tools/call` 无法绕过 `tools/list` 声明的范围；支持按任务场景（如仅字幕工作台、仅剧集元信息查询）分发不同的工具策略。
- **硬约束**：
  - 脱敏原则：快照与工具输出中绝对不包含 Cookie、临时签名 URL、本地绝对敏感路径或子进程 stderr。
  - 与主应用同二进制可执行文件：通过主程序追加 `--dawnsight-mcp` 参数直接作为轻量 MCP 服务器启动。

---

## 2. 构建思路与设计原则

1. **同进程二进制派生（In-Process Subcommand Spawn）**：
   - 不需要单独分发一个庞大的独立 Node.js/Python 服务。主程序在启动时检测 `std::env::args()` 是否包含 `--dawnsight-mcp`，若存在则直接进入 `run_stdio_server()`，资源消耗极低。
2. **基于快照的无状态交互（Snapshot-Based Isolation）**：
   - MCP 工具调用频繁。如果每个工具都去跨进程 IPC 实时锁死正在运行的 `libmpv` 播放器，极易引起 UI 掉帧卡顿。主程序在关键事件（切换视频、暂停、跳转）时异步写入脱敏的 `DawnsightMcpSnapshot` 快照，MCP 工具只读取该快照，保证瞬时响应。
3. **策略双重守护（Dual-Defense Policy）**：
   - 外部 Agent 即使尝试盲调未开放的工具名称，`policy::ToolPolicy` 也会在分发执行前强制阻断，确保数据安全。

---

## 3. 对外使用指南

### 在 Cargo workspace 中添加依赖

```toml
[dependencies]
dawnsight-mcp.workspace = true
```

### 代码使用示例

#### 1. 主程序入口处挂接 MCP 子命令检测

在桌面应用的主入口（如 `main.rs`）最顶部：

```rust
fn main() {
    // 如果命令行带 --dawnsight-mcp 参数，直接作为 MCP 服务器运行并退出
    if dawnsight_mcp::run_if_invoked() {
        return;
    }

    // 正常启动桌面 UI ...
}
```

#### 2. 配置 Agent 启动时的 MCP 服务器项

```rust
use std::path::Path;
use dawnsight_mcp::dawnsight_mcp_servers;

let snapshot_path = Path::new("D:/Movies/.dawnsight/agent-context.json");
// 自动生成符合 ACP / Claude 格式的 mcpServers JSON 配置
let mcp_config = dawnsight_mcp_servers(snapshot_path);
```

---

## 4. 内部子模块全景

`dawnsight-mcp/src/` 的主要实现模块如下；列表聚焦稳定的核心文件，内部辅助文件可随实现调整：

| 源码文件 | 模块名称 | 核心职责与导出项 |
| :--- | :--- | :--- |
| [`lib.rs`](./lib.rs) | 根模块 | • `run_if_invoked`: 进程入口劫持。<br>• `dawnsight_mcp_server_entry`: 构造 Agent 所需的 MCP 启动命令。 |
| [`server.rs`](./server.rs) | `server` | 遵循 MCP 规范的标准输入输出循环泵（Stdio Event Loop），处理请求路由与 JSON 响应封装。 |
| [`executor.rs`](./executor.rs) | `executor` | 固定 worker 数量的有界任务执行器；让独立工具并行运行，避免无限创建线程。 |
| [`policy.rs`](./policy.rs) | `policy` | • `McpToolProfile`: `All` / `Chat` / `SubtitleWorkshop` / `MetadataResolver` / `NoTools`。<br>• `ToolPolicy`: 工具可见性与调用权限双重校验器。 |
| [`tools.rs`](./tools.rs) | `tools` | 10 个标准工具的具体分发执行函数（`handle_tool_call`），与下游各 crate 联动处理业务。 |
| [`snapshot.rs`](./snapshot.rs) | `snapshot` | • `DawnsightMcpSnapshot`: 脱敏只读快照数据结构。<br>• 快照文件读写、版本控制（`SNAPSHOT_SCHEMA_VERSION`）与安全路径探测。 |
| [`build.rs`](./build.rs) | `build` | 汇总媒体、文稿、媒体库信息，组装构建 `DawnsightMcpSnapshot` 的辅助构造器。 |

---

## 5. 核心协作与数据流向

```mermaid
sequenceDiagram
    autonumber
    participant Main as 主应用进程
    participant Agent as Agent 进程
    participant Mcp as dawnsight-mcp 进程
    participant Snap as agent-context.json (快照)

    Main->>Snap: 视频播放时定时写入最新状态 (write_snapshot)
    Main->>Agent: 启动 Agent 并注入 MCP 启动配置
    Agent->>Mcp: 派生运行 dawnsight --dawnsight-mcp (stdio 连接)

    Agent->>Mcp: tools/list
    Mcp->>Mcp: 检查当前环境变量指定的 ToolPolicy
    Mcp->>Snap: 读取可用能力标记
    Mcp-->>Agent: 返回过滤后的工具清单

    Agent->>Mcp: tools/call (dawnsight_get_transcript_window, { radiusSec: 30 })
    Mcp->>Mcp: ToolPolicy 进行二次拦截
    Mcp->>Snap: 从只读快照中切片提取字幕
    Mcp-->>Agent: 返回该时间窗口的台词内容
```


## 视频与音频片段工具

主聊天默认在 Agent 设置中的「原生音视频片段」允许发送本地音视频（自动持久化并在切换 Agent 后保留），可随时切换为「仅使用截图和字幕」或「跟随启动环境变量」（`DAWNSIGHT_ALLOW_VIDEO_CLIPS=1`）。其中原生 MP4 视频片段仍额外受识图能力门控，章节任务与在线源保持禁用。

授权后，一级目录直接开放两个独立工具（`dawnsight_capture_frames` 保持 JPEG 截图保底，同时保留旧扩展协商兼容）：
- **`dawnsight_capture_audio_clip`**：按 `startMs`/`endMs` 或 `centerMs`/`atSec` + `beforeSec`/`afterSec` 截取本地单声道音频（默认 `mp3` 64kbps，可选 `wav` 16kHz PCM；默认 `audioTrackIndex=0`，可由模型指定音轨；最长 60 秒、上限 4 MiB，窗口终点不得超过当前播放锚点），返回标准 MCP `type: "audio"` 块。
- **`dawnsight_capture_video_clip`**：按时间区间截取本地 H.264/AAC MP4 片段，支持 `quality` 档位（`low` 360p@6fps 最长 20s、`standard` 默认 480p@12fps 最长 15s、`high` 720p@15fps 最长 10s；超体积预算自动降档一次）与可选 `audioTrackIndex`（默认 0），返回内嵌 `video/mp4` MCP 资源。

在支持 Code Mode 的 Agent 中，跨集检索与信号初筛（`library_context`、`episode_index`、`entity_timeline`、`episode_transcript`、`collect_chapter_evidence`、`audio_marks`）作为 Code Mode 编排域使用，可在 Agent 设置的「Code Mode 工具编排」中切换自动或关闭。

## 按需截图

`dawnsight_capture_frames` 只在允许识图的会话中提供。默认截取锚点的一张 JPEG，宽度上限 768 像素。先裁剪再等比缩小，不放大低分辨率画面。参数由 Agent 按本轮任务选择。

| 需求 | 调用参数 |
| --- | --- |
| 查看原片小字 | `{"quality":"original","crop":{"x":0.5,"y":0.5,"width":0.5,"height":0.5}}` |
| 比较不连续的三个位置 | `{"timestampsMs":[1234,2510,8000],"quality":"high","format":"webp"}` |
| 观察过去两秒的连续动作 | `{"beforeSec":2,"fps":12,"maxFrames":25}` |
| 优先选取切镜画面 | `{"radiusSec":3,"mode":"scene","sceneThreshold":0.4}` |

- `quality` 的 low、standard、high、ultra 分别限制宽度为 480、768、1280、1920 像素。可用 `width`（64 至 3840）覆盖，`format` 支持 jpeg、png、webp。original 保留裁剪后的原始尺寸，固定 PNG，不能指定宽度或有损格式。
- `crop` 从左上角起算，四个数值都是相对原画面的比例，矩形不得越界。
- `centerMs` 优先于 `atSec`。窗口每侧最多 7 秒，`fps` 范围 0.2 至 12，默认 1。窗口保留中心点，按帧数预算优先选场景切换，再补均匀采样。场景检测失败时使用均匀采样。
- `timestampsMs` 使用互不重复的非负整数，按时间升序返回。不能与中心、窗口、采样率或场景参数混用。标签表示请求的采样时间，实际画面取决于源视频帧时间。
- `maxFrames` 默认 15，最大 30。显式时间点超出帧数上限或单次图片合计超过 6 MiB（Base64 前）时返回错误，请减少张数或裁剪后重试。显式图片选项始终返回截图，旧式仅带时间窗口的请求保留视频协商行为。
