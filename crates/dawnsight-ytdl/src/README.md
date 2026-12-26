# dawnsight-ytdl

`dawnsight-ytdl` 是 Dawnsight 的在线流媒体解析与工具集成领域库。它封装了对 `yt-dlp` 的全生命周期管理，提供在线视频元数据解析、多分辨率清晰度优选、多浏览器 Cookie 安全注入、在线字幕自动抽取与可执行程序自动更新等能力。

---

## 1. 模块定位与职责

在 Dawnsight 架构中，`dawnsight-ytdl` 负责打通从公网流媒体 URL 到播放器可播放目标的转换链路：

```text
[用户输入在线 URL] (如 YouTube / Bilibili)
        │
        ▼
  [dawnsight-ytdl] ──(调度解析与 Cookie)──► yt-dlp CLI
        │
        ├───────────────────────┬────────────────────────┐
        ▼                       ▼                        ▼
[dawnsight-core::MediaSource] [dawnsight-player]         [dawnsight-subtitle]
(生成稳定的 Remote 标识)    (提供直链与格式参数给 Alhazen) (拉取并缓存在线字幕)
```

- **职责**：
  - 在线流媒体解析（`resolve`）：提取视频标题、时长、章节、可用格式与在线字幕，无需下载完整视频。
  - 清晰度决策（`playback`）：优先选择已合并音视频的直链。视频和音频分离时，配对两条 HTTP(S) 媒体直链，由 Alhazen 单实例同步播放。独立音轨无法配对时不推荐无声视频。
  - 登录态（`cookies`）支持 Chrome、Edge、Firefox 配置档案以及用户导入的 Netscape `cookies.txt`。浏览器模式仅供解析器使用，播放端需要 Cookie 的站点应选用文件模式。
  - 在线字幕转储（`subtitle`）：将远程字幕（WebVTT / JSON3）拉取并缓存转换为 `dawnsight-subtitle` 兼容的统一文稿。
  - 自动更新维护（`download`）：内置官方版本检查、二进制流式下载与 SHA-256 完整性验证。
- **硬约束**：
  - 脱敏安全原则：绝不将完整的 Cookie 凭据、私有签名 URL 记录到日志或暴露给前端 UI。
  - 启动时纯惰性：不主动连接网络或在无网络时阻断本地功能。

---

## 2. 构建思路与设计原则

1. **分离“解析元数据”与“下载视频”（Metadata Resolution vs. Video Fetching）**：
   - `yt-dlp -J` 解析流地址与元信息，Alhazen 拉取和解封装直链。音视频分离时，只有两个资源都支持查找才允许跳转。公开 HLS 由内核读取，不附加直链请求头，也不列入手动画质菜单。暂不解析 DASH 清单或分段下载描述。
   - 直链首播与切换时，视频和配对音轨分别从自己的 `http_headers` 读取 `User-Agent` 和 `Referer`。格式字段缺失或无效时，逐项使用顶层值。来源仍缺失时使用去除查询参数和片段的原始页面。只接受可打印 ASCII 字符，长度上限分别为 1024 和 4096 字节。其余字段（包括 `Cookie`、`Authorization`）一律忽略。请求头、媒体与字幕直链均不进入 IPC。
   - 解析命令忽略外部配置文件，浏览器模式只传入浏览器和配置档案，不导出浏览器 Cookie。文件模式把用户指定的文件导入应用目录，最大 4 MiB。解析和播放分别使用独立临时副本，使用结束后释放。复制失败直接返回错误，旧播放器留下的文件不读取也不删除。播放端按原始页面和实际请求目标约束登录态，解析器提供的 `Referer` 不能扩大 Cookie 的作用域。
2. **解析结果带锁缓存（Resolve Cache）**：
   - `YtdlService` 在内存中保存最近一次解析结果。只有原始页面 URL 完整匹配才能列出画质或复用播放目标。当前画质取自播放器快照，解析出新目标时不会提前改写选择。更新登录态会使缓存失效，之后需重新解析。
3. **JS 运行时环境感知（JS Runtime Detection）**：
   - 部分站点需要 JavaScript 运行时辅助解析。`runtime` 检测本机的 Deno、Node.js、QuickJS 和 Bun，将可用项传给 `yt-dlp`。

---

## 3. 对外使用指南

### 在 Cargo workspace 中添加依赖

```toml
[dependencies]
dawnsight-ytdl.workspace = true
```

### 代码使用示例

#### 1. 解析在线视频并获取推荐播放目标

```rust
use dawnsight_ytdl::YtdlService;

let ytdl = YtdlService::new();
let url = "https://www.youtube.com/watch?v=ba024k169s";

// 解析元数据并缓存本次结果
let result = ytdl.resolve(url)?;
println!("视频标题 {:?}", result.title);
println!("时长 {:?} ms", result.duration_ms);

// 首播前尚无当前画质。播放中传入 snapshot.playback_format_id.as_deref()。
let formats = ytdl.list_formats(url, None)?;
for fmt in &formats.formats {
    println!("画质选项 {} ({})", fmt.label, fmt.format_id);
}

// 播放器读取登录文件期间须保留 play_target，避免临时副本提前释放。
let play_target = ytdl.play_target(url, None)?;
println!("推荐格式 {}", play_target.format_id);
```

#### 2. 拉取并缓存该在线视频的字幕

```rust
let tracks = ytdl.list_subtitle_choices(url)?;
if let Some(track) = tracks.iter().find(|track| track.supported) {
    let transcript = ytdl.load_subtitle_choice(url, &track.id)?;
    println!("在线字幕已加载，共 {} 句", transcript.cues.len());
}
```

---

## 4. 内部子模块全景

`dawnsight-ytdl/src/` 的主要实现模块如下；列表聚焦稳定的核心文件，内部辅助文件可随实现调整：

| 源码文件 | 模块名称 | 核心职责与导出项 |
| :--- | :--- | :--- |
| [`lib.rs`](./lib.rs) | 根模块 | 重新导出公开接口；声明依赖边界。 |
| [`service.rs`](./service.rs) | `service` | • `YtdlService`: 统一对外业务门面，包含解析缓存与互斥并发锁。 |
| [`resolve.rs`](./resolve.rs) | `resolve` | 拼接命令行参数调用 `yt-dlp --dump-single-json`，反序列化原始视频与音轨数据。 |
| [`playback.rs`](./playback.rs) | `playback` | 验证格式和音轨配对，生成供播放器使用的 `YtdlPlayTarget`。 |
| [`headers.rs`](./headers.rs) | `headers` | 逐轨筛选请求头，校验来源地址与长度。 |
| [`cookies.rs`](./cookies.rs) | `cookies` | 枚举浏览器配置、测试登录态、管理导入文件与临时副本。 |
| [`subtitle.rs`](./subtitle.rs) | `subtitle` | 下载远程字幕源（VTT / JSON3），转换为统一的 `dawnsight_subtitle::Transcript` 结构。 |
| [`download.rs`](./download.rs) | `download` | 从 GitHub Releases 拉取最新稳定版 `yt-dlp.exe`，执行 SHA-256 校验和原子覆写。 |
| [`runtime.rs`](./runtime.rs) | `runtime` | 检测系统安装的 JS 引擎（Node.js / Bun / Deno / QuickJS），提升 YouTube 解密稳定性。 |
| [`provider.rs`](./provider.rs) | `provider` | `SubtitleProvider` 抽象策略接口，实现字幕语言代号标准化（如 `zh-Hans` -> `zh`）。 |
| [`paths.rs`](./paths.rs) | `paths` | 解析 yt-dlp 本地存放路径、Cookie 缓存文件位置与系统环境变量。 |
| [`model.rs`](./model.rs) | `model` | • `YtdlResolveResult`, `YtdlFormat`, `YtdlSubtitleTrack`, `YtdlStatus`, `YtdlInstallEvent`。 |
| [`error.rs`](./error.rs) | `error` | • `YtdlError` 与 `YtdlErrorCode`（`NotConfigured`、`ResolveFailed`、`LoginRequired` 等）。 |

---

## 5. 核心协作与数据流向

```mermaid
sequenceDiagram
    autonumber
    participant UI as 前端 / 调用方
    participant Svc as YtdlService
    participant Ck as cookies 模块
    participant Bin as yt-dlp 进程
    participant Pb as playback 模块
    participant Player as PlayerService

    UI->>Svc: resolve(page_url)
    Svc->>Ck: 准备已配置的 Cookie 参数
    Ck-->>Svc: 临时安全的 Cookie 参数
    Svc->>Bin: yt-dlp -J 与所选登录态参数
    Bin-->>Svc: 返回完整 JSON 元数据
    Svc->>Svc: 存入 CachedResolve 缓存
    Svc-->>UI: 返回标题、时长、章节列表

    UI->>Svc: play_target(url, format_id)
    Svc->>Pb: 根据当前缓存计算最优格式配对
    Pb-->>Svc: 带逐轨请求参数的播放目标
    Svc->>Ck: 文件模式申请播放临时副本
    Svc-->>Player: 桌面命令在进程内提交播放目标
    Player-->>UI: 播放状态与画质标识
```
