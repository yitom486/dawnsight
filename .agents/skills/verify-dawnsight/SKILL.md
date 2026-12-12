---
name: verify-dawnsight
description: Dawnsight 分层验证与 CI 门禁手册。在提交代码、发起/合并 PR、或验证前端、ACP sidecar、Rust workspace、MCP stdio 黑盒测试与 Windows 原生播放链路时使用。
---

# Dawnsight 验证与 CI 门禁

## 1. 前端与契约门禁

```bash
bun run lint:all   # check:contracts + tsc --noEmit + oxlint
bun run test       # Vitest 全量
bun run build      # Vite 生产构建
```

- 本地若运行 Node v26+ 遇到 `happy-dom` `localStorage` 初始化异常，可在当次命令前临时加 `NODE_OPTIONS="--no-experimental-webstorage"`；不得写入仓库脚本或 CI 配置。

## 2. ACP Sidecar 与下载脚本验证

```bash
node scripts/build-acp-engine.mjs
node scripts/test-acp-sidecar.mjs
node --test scripts/fetch-pinned-archive.test.mjs
```

- `build-acp-engine.mjs` 从 `@yitom/acp-client` 编译单文件 `bin/acp-engine`，Tauri 打包与 CI 验证前需先生成。

## 3. Rust Workspace 与 MCP 协议黑盒门禁

```bash
cargo fmt --all --check
cargo test --workspace --lib
cargo test --locked -p dawnsight-updater --test delta_loopback
cargo test -p dawnsight-mcp --features test-support --test chapter_blackbox_stdio
cargo clippy --workspace --all-targets -- -D warnings
```

- 平台差异：
  - Windows / macOS：`dawnsight-player` 的 `cargo test --lib` 需使用 `--exclude dawnsight-player`（其原生 mpv 链路在 Windows 通过下述播放夹具专项验证）。
  - 无 `webkit2gtk-4.1` / `libmpv-dev` 的本地 Linux 开发机：可先跑 `cargo test --workspace --exclude dawnsight-app --exclude dawnsight-player --lib`、`chapter_blackbox_stdio` 与对应 crate 的 `clippy`，再交由 GitHub Actions CI 覆盖全量桌面构建。

## 4. Windows 原生加载与确定性播放验证

```powershell
node scripts/test-playback-fixture.mjs
```

- 依次验证已暂存 `libmpv-2.dll` 加载（`windows_runtime_gate`）、合成 MP4 本地播放与 loopback HTTP 播放，不依赖外部网络。
- 深入排查 Windows loader（如 `0xc06d007e` / `STATUS_ENTRYPOINT_NOT_FOUND`）与日志目录回退见 [windows-runtime.md](../../../docs/testing/windows-runtime.md)。
- Headless 解码性能基线（`baseline_local_playback`）与平台手工冒烟清单见 [ARCHITECTURE.md](../../../ARCHITECTURE.md)。

## 5. GitHub Actions CI 分工

- `Validate (frontend)`（Ubuntu）：Bun 依赖缓存、`fetch-pinned-archive.test.mjs`、`bun run lint:all`、`bun run test`、`bun run build`。
- `Validate (linux|windows|macos)`：原生工具安装（`.github/actions/setup-native-tools`）、ACP sidecar 构建与冒烟、Rust 测试与 `clippy`。仅 Linux 运行 `cargo fmt --all --check`、增量更新回环测试 `delta_loopback` 与 `chapter_blackbox_stdio`。
- `Build Windows debug installers`：手动运行时构建。推送或 PR 涉及打包、依赖、原生工具或发布配置时构建，无法比对变更时也构建。Windows 的 `test-playback-fixture.mjs` 在每次 CI 都执行。
- `Linux bundle check`（`.github/workflows/linux-bundle-check.yml`）：涉及 Linux 打包或 `acp-engine` 改动时解包 AppImage 和 deb，校验 `/usr/share/dawnsight/acp-engine` 可启动。手动启用 `include_rpm` 可同时验证 RPM 的压缩格式、解包和 sidecar 启动。
