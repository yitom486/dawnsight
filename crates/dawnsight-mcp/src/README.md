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

工具契约由 [dawnsight-core](../../dawnsight-core/src/tool_contract.rs) 维护。当前定义 25 个工具名，单次会话只开放其中一部分。客户端用 `server/discover` 或旧版 `initialize` 获取使用说明，用 `tools/list` 读取当前目录。每次 `tools/call` 都重新校验授权，客户端声明支持某种格式不会授予访问权限。

| 会话 | 可用范围 |
| --- | --- |
| `chat` | 播放锚点、台词和剧情等工具。识图、音视频片段、批注和字幕操作还受各自的能力与授权限制。 |
| `chapter` | 只开放 `CHAPTER_TASK_TOOLS` 的 10 个工具，用于读取证据、剧情记忆、大纲、章节取证、草稿与提交。缺少受信的 `chapterTask` 时目录为空。旧版宿主用 `chat` 传入章节快照时同样受限。 |
| `watched` 和 `watched-visual` | 只查本轮已看台词。视觉会话可按台词引用请求画面，宿主复核文件版本、授权时间段和台词。 |
| `subtitle-workshop` | 仅提供字幕行读取和整轨写入。写入还会校验快照权限。 |
| `metadata-resolver` 和 `no-tools` | 不提供 Dawnsight 工具。 |

章节工具禁止跳转播放、提出私人批注、改写字幕或调用普通聊天的通用截图。章节截图只接收章节和时间点，任务、尝试、剧集和文件路径由宿主提供。输出给模型的画面证据不包含本地路径。

已看问答的 `dawnsight_search_watched` 可设置 `contextLines`。省略或传 0 时只返回命中。传 1 或 2 时必须提供非空 `query`，当前页每条命中会附上 `before` 和 `after` 数组，各含至多指定数量的同集、同一连续观看区间的原句。每句独立保留 `ref` 与 `afterAnchor`，不计入分页命中数。已知引用或需要更长上下文时使用 `dawnsight_watched_context`。

---

## 2. 构建思路与设计原则

- 桌面程序通过 `--dawnsight-mcp` 启动独立的 stdio 子进程。主聊天与章节任务分别使用 `agent-context.json` 和 `chapter-agent-context.json`。Alhazen 按请求时间取帧，MCP 不持有播放窗口或显卡句柄。
- 只读请求可并行执行，重型查询最多并行两项，等候名额时不持有读锁。写入请求独占执行。
- 主聊天的字幕窗口、搜索和区间取证可复用同一版本的本地已选字幕。仅保留一条轨道的解析数据和按需建立的索引，每轮重新授权并核验来源，按当前问题重算结果和回看引用。详见[复用条件与连续追问基准](../../../docs/tools/02-mcp-parallel-tool-execution.md#22-本地聊天如何复用字幕和截图)。
- 同一轮主聊天的本地截图可以跨批次继续解码。每次只补齐缺失画面，返回前复核媒体版本、文件变更时间及权限。最多保留一个解码会话，空闲 2 秒后释放。详见[连续截图对照测试](../../../docs/tools/02-mcp-parallel-tool-execution.md#23-复测本地-stdio-延迟)。
- 主聊天的 `dawnsight_seek_playback` 使用[文件通知](control.rs)等待宿主确认。宿主只在有媒体锚点的提问期间监听。请求和回执均以原子替换方式发布，用随机 nonce 配对，最长等待 8 秒。回执表示播放器已接受的跳转位置，画面解码和呈现仍是异步的。
- 收到 `notifications/cancelled` 后，服务端停止等待解码名额，通知关联的媒体处理流程并丢弃迟到的回复。章节取证在提交前收到取消时回滚并清理本次图片。已提交的事务和播放器已执行的跳转不会撤销。
- `dawnsight_get_audio_marks` 对指定时间窗解码一次，再从同一份源音频分别生成 16 kHz 静音和 48 kHz 响度分析所需的数据。响度滤波器仅保留 400 毫秒的加权平方值。不同会话之间不缓存原始音频。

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
| [`policy.rs`](./policy.rs) | `policy` | 依据会话类型和快照权限生成目录，校验调用。 |
| [`tools/mod.rs`](./tools/mod.rs) | `tools` | 将授权后的请求和取消信号传给相应工具。 |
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

只有已授权「原生音视频片段」的主聊天可请求本地片段。两个工具都使用半开区间 `[startMs, endMs)`，终点不得超过提问位置或已知媒体时长。解码数据不足以覆盖请求区间时返回错误。

时间字段须为非负整数。显式指定起止时间时必须同时传入 `startMs` 和 `endMs`，且不能再传相对窗口参数。使用相对窗口时，中心可选 `centerMs` 或 `atSec`，默认使用提问位置。窗口可用 `beforeSec` 和 `afterSec` 指定，也可单独用 `radiusSec`。混用两种中心或窗口、传入未知字段均会被拒绝。

- `dawnsight_capture_audio_clip` 截取 16 kHz 单声道 PCM 音频。默认取提问前 10 秒，最长 60 秒、上限 4 MiB，仅接受 `wav`。`audioTrackIndex` 按音轨顺序从 0 开始，默认取第一条，最大为 31。根据客户端能力，以音频块或内嵌资源返回。
- `dawnsight_capture_video_clip` 还要求开启识图。以内嵌资源返回无声 H.264 MP4，默认取提问前 4 秒。`quality` 可选 `low`、`standard`（默认）或 `high`，上限分别为 20 秒 / 4 MiB、15 秒 / 6 MiB、10 秒 / 8 MiB。需要声音时用相同区间单独请求 WAV，视频工具不接受 `audioTrackIndex`。协商 MP4 的截图窗口在编码失败时仍可返回截图。

在支持 Code Mode 的 Agent 中，跨集检索与信号初筛（`library_context`、`episode_index`、`entity_timeline`、`episode_transcript`、`collect_chapter_evidence`、`audio_marks`）作为 Code Mode 编排域使用，可在 Agent 设置的「Code Mode 工具编排」中切换自动或关闭。

## 按需截图

`dawnsight_capture_frames` 只在允许识图的会话中提供。默认截取锚点的一张 JPEG，宽度上限 768 像素。先裁剪再等比缩小，不放大低分辨率画面。参数由 Agent 按本轮任务选择。

| 需求 | 调用参数 |
| --- | --- |
| 查看原片小字 | `{"quality":"original","crop":{"x":0.5,"y":0.5,"width":0.5,"height":0.5}}` |
| 比较不连续的三个位置 | `{"timestampsMs":[1234,2510,8000],"quality":"high","format":"png"}` |
| 观察过去两秒的连续动作 | `{"beforeSec":2,"fps":12,"maxFrames":25}` |
| 优先选取切镜画面 | `{"radiusSec":3,"mode":"scene","sceneThreshold":0.4}` |

- `quality` 的 low、standard、high、ultra 分别限制宽度为 480、768、1280、1920 像素。可用 `width`（64 至 3840）覆盖，`format` 支持 jpeg 和 png。original 保留裁剪后的原始尺寸，固定 PNG，不能指定宽度或有损格式。
- `crop` 从左上角起算，四个数值都是相对原画面的比例，矩形不得越界。
- `centerMs` 优先于 `atSec`。窗口每侧最多 7 秒，`fps` 范围 0.2 至 12，默认 1。窗口保留中心点，按帧数预算优先选场景切换，再补均匀采样。场景检测失败时使用均匀采样。
- `timestampsMs` 使用互不重复的非负整数，按时间升序返回。不能与中心、窗口、采样率或场景参数混用。标签表示请求的采样时间，实际画面取决于源视频帧时间。
- `maxFrames` 默认 15，最大 30。显式时间点超出帧数上限或单次图片合计超过 6 MiB（Base64 前）时返回错误，请减少张数或裁剪后重试。生产构建的显式截图和旧版时间窗口请求均返回图片。

### 同一轮提问内的画面复用

- 本地聊天按媒体版本、提问锚点、请求时间和实际截图参数匹配，只在当前 MCP 进程内保留编码后的 JPEG 或 PNG。最多保留 30 张、合计 6 MiB，优先淘汰最近最少使用的图片。部分命中时只为缺失时间点取帧，所有返回图片一起计算本次预算。场景模式只保留最近一次成功采样的时间点。相同窗口、中心、帧数上限、帧率和切镜阈值可以沿用这些时间点。扫描失败后回退到均匀采样，下次请求重新检测。
- 取帧前后核对上下文与媒体文件版本。切换问题、媒体或权限后，上一轮结果失效。章节任务和已看问答各自校验权限，不读取聊天缓存。
- 已看问答只在本次提问的宿主内复用同一台词引用、同一采样点的 JPEG。每次请求消耗一次额度，读取前和交付前都要核对实际观看区间、文件版本和台词。严格区间不使用末帧补齐。
- 批量取帧只对选中的画面做 RGB 转换和编码。Linux 联调引擎支持让 NVDEC 跳过无用画面的像素回读。选中画面仍需读回编码，MCP 不持有播放器的显存或窗口句柄。
