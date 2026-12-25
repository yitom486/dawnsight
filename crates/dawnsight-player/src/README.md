# dawnsight-player

`dawnsight-player` 是 Dawnsight 的原生多媒体播放核心领域库。它通过 `libmpv`（基于 `libmpv2` 绑定）直接驱动操作系统的原生窗口句柄（Native Surface）进行硬件加速视频渲染，同时维护着高内聚的播放状态机与快照流。

---

## 1. 模块定位与职责

在 Dawnsight 架构中，`dawnsight-player` 承担真正的视音频播放引擎职责：

```text
[React 前端 / Webview]
        │ (Tauri Commands / Events)
        ▼
[apps/desktop] (提供 Native Window HWND/NSView 句柄)
        │
        ▼
 [dawnsight-player] ──(PlayerService 状态机)
        │
        ▼
 [mpv::LibMpvPlayer] ──(C-FFI / libmpv2)──► libmpv.dll / libmpv.dylib (Native 硬件加速渲染)
```

- **职责**：
  - 承载 Native Surface 挂载：通过接收系统级原生窗口标识符（`wid`），使 libmpv 直接将像素渲染到窗口背景，**坚决杜绝 HTML `<video>` 或 Canvas 逐帧拷贝伪装播放**。
  - 维护单一真实数据源状态机（`PlayerSnapshot`）：精确聚合播放状态（`Idle` / `Loading` / `Playing` / `Paused` / `Error`）、当前时间戳、总时长、音量、倍速、视频宽高比及音视频字幕轨道信息。
  - 消费 `dawnsight-core::MediaSource`，统一处理本地文件播放与在线流媒体解析目标。
  - 异步事件轮询与转换：将 libmpv 的底层属性变动（Property Observe）和核心事件转化为上层易于处理的 `PlayerEvent`。
- **硬约束**：
  - 严防 FFI 内存与句柄泄漏：确保应用退出时执行优雅的 `shutdown()`。
  - 前端与上层 UI 绝对不感知 mpv handle、指针或 FFI 结构体；仅通过纯净的 `PlayerSnapshot` 交互。

---

## 2. 构建思路与设计原则

1. **原生表面渲染（True Native Rendering）**：
   - 网页容器自带的 Chromium 播放能力在解码高码率 4K HEVC/AV1、多轨道内嵌 ASS 样式字幕、音频透传等方面限制诸多。通过将窗口客户区绑定到 libmpv，获得了媲美 IINA / mpv 原生应用的解码性能与色彩准确度。
2. **状态快照模式（State Snapshot Pattern）**：
   - 播放器的进度更新非常频繁（每秒多次）。如果直接将底层每次细微变动广播给 React，会导致前端渲染管线崩溃。`PlayerService` 维护一个高频更新的内部快照 `PlayerSnapshot`，仅在状态跃迁、关键节点或受控节流时向上分发，保证了 UI 响应的高吞吐与低开销。
3. **软超时与防假死机制（Demux Timeout Protection）**：
   - 在线流媒体（如 YouTube）通过外部 hook 加载时，网络抖动可能导致 mpv 的 demux 阶段永久挂起。本模块设置了 `REMOTE_DEMUX_TIMEOUT`（12秒保护期），超时自动触发降级并向用户暴露明确的业务可读错误。

---

## 3. 对外使用指南

### 在 Cargo workspace 中添加依赖

```toml
[dependencies]
dawnsight-player.workspace = true
```

### 代码使用示例

#### 1. 初始化服务并绑定窗口句柄

```rust
use dawnsight_player::PlayerService;
use dawnsight_core::MediaSource;

let mut player = PlayerService::new();

// 传入 Tauri 窗口的平台原生句柄 (Windows HWND / macOS NSView / X11 Window ID)
let window_wid: i64 = 0x12345678;
player.attach_backend_with_wid(window_wid)?;

// 打开本地视频
let source = MediaSource::local("D:/Videos/demo.mp4");
player.open(&source)?;

// 播放控制
player.play()?;
player.seek(15.5)?; // 跳转到 15.5 秒
player.set_speed(1.25)?; // 1.25 倍速
```

#### 2. 读取当前播放快照

```rust
let snapshot = player.snapshot();
println!("状态: {:?}", snapshot.status);
println!("进度: {:.1}s / {:.1}s", snapshot.position, snapshot.duration);
println!("音量: {}%", snapshot.volume);
```

---

## 4. 内部子模块全景

`dawnsight-player/src/` 的主要实现模块如下；列表聚焦稳定的核心文件，内部辅助文件可随实现调整：

| 源码文件 | 模块名称 | 核心职责与导出项 |
| :--- | :--- | :--- |
| [`lib.rs`](./lib.rs) | 根模块 | 重新导出公开接口；声明依赖边界。 |
| [`service.rs`](./service.rs) | `service` | • `PlayerService`: 核心服务聚合，提供所有播放控制命令与快照管理。 |
| [`mpv/mod.rs`](./mpv/mod.rs) | `mpv` | • `LibMpvPlayer`: 底层 `libmpv2::Mpv` 实例的拥有者。<br>• 配置 mpv 参数（vo, hwdec, wid, ytdl-format, 网络优化参数等）。<br>• 属性观察与底层 FFI 事件轮询泵。 |
| [`model.rs`](./model.rs) | `model` | • `PlayerSnapshot`: 聚合播放器全部状态的纯数据结构。<br>• `PlayerState`: `Idle` / `Loading` / `Playing` / `Paused` / `Error`。<br>• `PlayerEvent`: 向上层派发的状态变动事件。 |
| [`source.rs`](./source.rs) | `source` | 重新导出 `dawnsight_core::MediaSource` 与 `MediaSourceKind`，保持 API 语义整洁。 |
| [`error.rs`](./error.rs) | `error` | • `PlayerError` 与 `PlayerErrorCode`（`NotInitialized`, `LoadError`, `CommandFailed`, `PropertyFailed`, `UnsupportedMedia`）。 |

---

## 5. 核心协作与数据流向

```mermaid
flowchart TD
    subgraph 外部调用 (Tauri/Desktop)
        Cmd[播放控制: open / play / seek]
        Poll[轮询状态: snapshot()]
    end

    subgraph dawnsight-player 内部
        Svc[PlayerService]
        Snap[(PlayerSnapshot)]
        Backend[mpv::LibMpvPlayer]
    end

    subgraph Native 运行时
        MPV[libmpv.dll / libmpv2]
        WinSurface[操作系统原生窗口 Wid]
    end

    Cmd --> Svc
    Poll --> Svc
    Svc -->|更新与读取| Snap
    Svc -->|下发指令| Backend
    Backend -->|FFI 调用| MPV
    MPV -.->|直接画面渲染| WinSurface
    MPV -- 事件与属性变化 --> Backend
    Backend -->|更新状态| Svc
```

## 6. Alhazen 本地播放实验

可选 feature `alhazen` 提供独立的 [AlhazenPlayer](./alhazen.rs)。它接收本地 `MediaSource` 和可选的 SRT 字节，读取真实视频帧。调用 `sample()` 时，快照的毫秒位置和当前所有字幕共用一次时钟读数。字幕按纯文本处理。

在仓库根目录运行以下命令。沿用播放器的 libmpv 链接环境，x86_64 编译 rav1d 还需要 NASM。

```bash
cargo test --locked -p dawnsight-player --features alhazen
cargo run --locked -p dawnsight-player --features alhazen --example alhazen_probe -- \
  crates/dawnsight-player/tests/fixtures/seek.webm crates/dawnsight-player/tests/fixtures/seek.srt
```

示例打印首帧、字幕变化及实际观察到的不同帧数。可以换成本地 VP9 或 AV1 视频和外挂 SRT。测试片在 1300 毫秒显示两条字幕，1500 毫秒只剩第二句，回到 750 毫秒时字幕为空。测试片可用以下命令在空目录重新生成。

```bash
ffmpeg -f lavfi -i testsrc2=size=64x48:rate=10:duration=2 -c:v libvpx-vp9 -g 10 -pix_fmt yuv420p -an -bitexact seek.webm
```

独立探针关闭音频输出，不写入观看记录。桌面通过 `PlayerService` 使用 `PlaybackBackend`，具体后端的创建集中在 `service/attach.rs`。播放器库的 `alhazen` 功能保持可选。实验桌面启用该功能时默认选择 Alhazen，可设置 `DAWNSIGHT_PLAYER=mpv` 切回原有后端。

### 本地字幕联调

将含有字幕解析和内嵌音轨切换接口的 Alhazen 开发分支放在同级的 `../alhazen-core` 目录，保持版本和依赖与锁定的 0.9.2 兼容。使用下列命令显式加载 Cargo 路径覆盖和对应的解析接口。普通 Cargo 构建继续使用发布版本。

```bash
cargo --config .cargo/alhazen-local.toml test --locked -p dawnsight-player --features alhazen
cargo --config .cargo/alhazen-local.toml check --locked -p dawnsight-app
```

本地后端用 `SubtitleTrack::parse_bytes` 识别 SRT、WebVTT 和 ASS/SSA，按播放时钟查询重叠字幕，以纯文本发送变化事件。已发布版本保留 SRT 和基础 WebVTT 转换。字幕文件替换失败时保留当前轨道。跨集回看先清空旧字幕，核对文件版本并完成定位后才恢复显示。

### 内嵌字幕

本地配置支持 MKV 和 MP4 的内嵌文本轨。播放器用所有流的零基序号定位轨道，再用容器 ID 读取字幕包。手动选择时，桌面工作线程在播放器锁外用独立解复用器提取轨道。加载完成后校验媒体与选择请求，切换媒体、关字幕或选择其他轨道都会使旧请求失效。同一次打开中已解析的轨道按需缓存。位图字幕和不可用的轨道返回错误并保留当前选择。

`tests/fixtures/tracks.mkv` 和 `tracks.mp4` 使用 `seek.webm` 的合成 VP9 帧。视频位于序号 0，序号 1、2 分别对应 ID 42 和 7，前一秒显示 First 或 Second。MKV 还包含位图轨道。跨集测试从 MKV 的第一轨切到 MP4 的第二轨，回到 MKV 时应恢复第一轨。

首次加载 MKV 仍需遍历容器。自动重开和跨集回看期间的首次提取在播放器操作中同步执行，大文件可能需要等待。发布版 0.9.2 未开启这条内嵌字幕路径。

### 双音轨联调

使用本地 Cargo 配置运行 `cargo --config .cargo/alhazen-local.toml test --locked -p dawnsight-player --features alhazen --lib audio_tests`。测试用虚拟声卡采样两条音轨，可以在没有扬声器的环境运行。桌面正常播放需要可用的音频输出设备。

参见[样片与预期结果](../tests/fixtures/README.md)。Dawnsight 按全流序号选轨，Alhazen 用容器 ID 切换，回看时以全流序号保存和恢复选择。切轨要求媒体可跳转且已启用音频输出。HLS 音轨使用独立接口。
