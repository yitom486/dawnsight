# dawnsight-player

`dawnsight-player` 是 Dawnsight 的原生多媒体播放核心领域库。它基于自主演进的 Apache-2.0 播放内核 `alhazen-core` 驱动硬件与纯 Rust 解码，维护高内聚的播放状态机、观看区间追踪、同集/跨集回看队列与快照流，并向桌面端 GPU Underlay 渲染线程提供帧源（`AlhazenFrameSource`）。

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
 [alhazen_backend] ──► alhazen-core (纯 Rust + OS GPU 硬解，零 libmpv 依赖)
```

- **职责**：
  - 维护单一真实数据源状态机（`PlayerSnapshot`）：播放状态、时间戳、时长、音量、倍速、观看区间、回看队列与字幕延迟。
  - 通过 `PlaybackBackend` 抽象驱动 `AlhazenBackend`，并将 `AlhazenFrameSource` 与控制互斥锁解耦，防止渲染线程阻塞在 IPC 命令上。
  - 统一处理本地文件、外挂/内嵌文本字幕（SRT / WebVTT / ASS / tx3g）、多音轨切换与跨集原片回看。
- **硬约束**：
  - 禁止依赖 `libmpv` / `libmpv2` 或 HTML `<video>` / Canvas 逐帧回读伪装播放。
  - 所有错误通过 `PlayerError` 输出固定中文业务 `message`，实现细节仅写 `details` 与 `tracing`。

---

## 2. 验证与门禁

```bash
# 本地联调同级 ../alhazen-core 开发分支（启用内嵌字幕与多音轨切换）
source .plan/alhazen-env.sh
cargo --config .cargo/alhazen-local.toml test --locked -p dawnsight-player --lib
cargo --config .cargo/alhazen-local.toml test --locked -p dawnsight-player --tests
cargo --config .cargo/alhazen-local.toml test --locked -p dawnsight-app --test windows_runtime_gate
DAWNSIGHT_CARGO_ARGS="--config .cargo/alhazen-local.toml" node scripts/test-playback-fixture.mjs
```

- `tests/alhazen.rs`：字幕偏移、解码帧与精准 seek、内嵌字幕与并发取消、跨集回看与 20,000 句长字幕二分查找。
- `tests/alhazen_blackbox.rs`：离线黑盒门禁——观看区间防跳看/防回看污染、手动接管与锚点控制、多格式字幕与错误隔离、`NullOutput` 双音轨零串扰与跨集回看音轨/字幕双恢复。
- `apps/desktop/src-tauri/tests/windows_runtime_gate.rs`：无 `libmpv` 依赖与资源卫生门禁。
- `scripts/test-playback-fixture.mjs` + `playback_fixture_e2e.rs`：本地文件 + 回环 HTTP Range 真实播放门禁。
