# dawnsight-player

`dawnsight-player` 是 Dawnsight 的原生多媒体播放核心领域库。它基于自主演进的 Apache-2.0 播放内核 `dawnsight-engine`（工作区别名 `alhazen-core`） 驱动硬件与纯 Rust 解码，维护高内聚的播放状态机、观看区间追踪、同集/跨集回看队列与快照流，并向桌面端 GPU Underlay 渲染线程提供帧源（`AlhazenFrameSource`）。

---

## 1. 模块定位与职责

```text
[React 前端 / WebView（透明叠层与字幕/HUD）]
        │ (Tauri Commands / Events)
        ▼
[apps/desktop] (Wayland/X11/macOS/Windows GPU Underlay Presenter)
        │
        ▼
 [dawnsight-player] ──(PlayerService 状态机 + 回看队列 + 观看区间)
        │
        ▼
 [alhazen_backend] ──► dawnsight-engine (纯 Rust + OS GPU 硬解，零 libmpv 依赖)
```

- **职责**：
  - 维护单一真实数据源状态机（`PlayerSnapshot`）：播放状态、时间戳、时长、音量、倍速、观看区间、回看队列与字幕延迟。
  - 通过 `PlaybackBackend` 抽象驱动 `AlhazenBackend`，并将 `AlhazenFrameSource` 与控制互斥锁解耦，防止渲染线程阻塞在 IPC 命令上。
  - 统一处理本地文件、外挂/内嵌文本字幕（SRT / WebVTT / ASS / tx3g）、多音轨切换与跨集原片回看。
  - [分离音视频直链](./alhazen_backend/split.rs)共用一个播放器和音频时钟。两路都支持定位时才能跳转。两路探测共用 12 秒超时，每路最多预留一个待交付的包。
  - [直链请求](./alhazen_backend/network.rs)按轨道接收 `User-Agent` 与 `Referer`。每次续读、跳转和重定向都重新核对目标。跨源重定向不转发自定义请求头或登录态，HTTPS 禁止降级。公开 HLS 由内核读取，不附加直链凭据。
  - [清晰度切换](./service/quality.rs)先记录请求归属和快照版本，再在播放器锁外探测新流并解码首帧。播放时提前准备交接位置，暂停时就地确认。仅当请求仍有效且两路时钟相差不超过 40 毫秒时交接，交接时不再发起跳转。失败时保留原画质，迟到的结果不能覆盖拖动、换片、停止或后续选择。
- **硬约束**：
  - 禁止依赖 `libmpv` / `libmpv2` 或 HTML `<video>` / Canvas 逐帧回读伪装播放。
  - 所有错误通过 `PlayerError` 输出固定中文业务 `message`，实现细节仅写 `details` 与 `tracing`。

---

## 2. 验证与门禁

```bash
cargo test --locked -p dawnsight-player --tests
cargo test --locked -p dawnsight-app --test windows_runtime_gate
node scripts/test-playback-fixture.mjs
```

- `tests/alhazen.rs`：字幕偏移、解码帧与精准 seek、内嵌字幕与并发取消、跨集回看与 20,000 句长字幕二分查找。
- `tests/alhazen_blackbox.rs`：离线黑盒门禁——观看区间防跳看/防回看污染、手动接管与锚点控制、多格式字幕与错误隔离、`NullOutput` 双音轨零串扰与跨集回看音轨/字幕双恢复。
- `apps/desktop/src-tauri/tests/windows_runtime_gate.rs`：无 `libmpv` 依赖与资源卫生门禁。
- `scripts/test-playback-fixture.mjs` + `playback_fixture_e2e.rs`：本地文件 + 回环 HTTP Range 真实播放门禁。
- [回环播放测试](../tests/alhazen_split_http.rs)用 WebM 和 WAV 验证双路同步、前后跳转、音频输出丢失和不可定位的音源。另测逐轨请求头、导入 Cookie 的作用域、公开 HLS 的相对分段、切换失败后的重试和不同播放器之间的请求隔离。
- [网络测试](./alhazen_backend/network/tests.rs)覆盖重定向、断流续读、资源重开与拒绝错位的 HTTP Range 响应。
