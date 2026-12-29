---
name: verify-dawnsight
description: Dawnsight 分层验证与 CI 门禁手册。在提交代码、发起/合并 PR、或验证前端、原生 ACP、Rust workspace、MCP stdio 黑盒测试与 Windows 原生播放链路时使用。
---

# Dawnsight 验证与 CI 门禁

## 1. 前端与契约门禁

```bash
bun run lint:all   # check:contracts + tsc --noEmit + oxlint
bun run test       # Vitest 全量
bun run build      # Vite 生产构建
```

- 本地若运行 Node v26+ 遇到 `happy-dom` `localStorage` 初始化异常，可在当次命令前临时加 `NODE_OPTIONS="--no-experimental-webstorage"`；不得写入仓库脚本或 CI 配置。

## 2. 原生 ACP 与下载脚本验证

```bash
cargo test --locked -p dawnsight-app --test native_acp_engine -- --test-threads=1
node --test scripts/fetch-pinned-archive.test.mjs
```

## 3. Rust Workspace 与 MCP 协议黑盒门禁

```bash
cargo fmt --all --check
cargo test --workspace --lib
cargo test --locked -p dawnsight-updater --test delta_loopback
cargo test -p dawnsight-mcp --features test-support --test chapter_blackbox_stdio
cargo clippy --workspace --all-targets -- -D warnings
```

- CI 在 Windows 和 Linux 上执行完整工作区测试。本机缺少桌面开发库时，记录未覆盖的检查并核对 CI 结果。

## 4. 原生播放与许可验证

```bash
bun run check:licenses
node scripts/test-alhazen.mjs
node scripts/test-playback-fixture.mjs
```

- 完整播放脚本先执行 `windows_runtime_gate`，再对 WebM、MKV、MP4 各验证本地播放与回环 HTTP 播放。`--fixture-only` 只测回环，不能代替完整验证。

## 5. GitHub Actions 与发布

- 改工作流先运行 `node --test .github/scripts/*.test.mjs` 和 `actionlint .github/workflows/*.yml`。用 `.github/scripts/ci-scope.mjs` 核对改动范围。
- 普通推送和 PR 按路径分配任务。已知文档仅检查分流逻辑，前端跑脚本、契约、静态检查、测试和生产构建，Rust 跑契约与 Windows、Linux 原生检查。依赖、打包配置、工作流或无法判断的变更触发全套必需检查。手动 CI 还会检查 RPM 和运行公网诊断，可按需选 `include_macos`。
- Linux 安装包检查核对许可文件与动态链接，拒绝打入 FFmpeg、libmpv 和旧 ACP sidecar。需要单独排查时可手动运行 `linux-bundle-check.yml`。
- 需要试打包时手动运行 `release.yml`，保留空标签与默认选项。候选验证签名和分块索引，不发布。正式标签优先复用同一提交的有效候选，重新验签并检查主仓草稿、旧仓更新清单。没有合格候选时完整构建。
- `release-macos.yml` 随标签独立启动，也可在试打包时对同一提交并行启动一次。必需平台就绪时仅选取已通过的同提交 Mac 包。缺包、排队、失败时遵循 [AGENTS.md](../../../AGENTS.md) 的规则，不等、不重跑，只发布通过检查的 Windows 与 Linux。
