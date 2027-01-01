# Dawnsight 原生音频

## 当前构建

工作区固定引用 [Dawnsight 的 Alhazen 分支提交](https://github.com/yitom486/alhazen-core/commit/124dcd0814b9c85055152f77c42b1ef543ecc1c2)。Cargo 按提交拉取源码，构建使用 Rust 1.95 或以上版本。应用不启用 `ffmpeg-cli`。原生音频和视频后端由工作区显式启用，即使没有可用的硬件解码器，HLS 中的 AVC 和 HEVC 也可以走软件解码。

| 情况 | 播放行为 |
| --- | --- |
| 系统无法打开 AC-3 / E-AC-3 / ALAC | 尝试内置 Rust 解码器。多声道按 WAVE 顺序交给混音器，双声道输出保留中置对白。 |
| 默认音轨没有可用解码器 | 先试其他默认轨，再按容器顺序尝试其他音轨。手动选择失败时保留原轨。 |
| 播放中连续三次解码失败 | 尝试同一音轨尚未使用的后端，从下一个包继续，可能有短暂缺音。跳转保留已工作的后端。 |
| 默认设备失效 | 系统已完成重定向时继续播放。设备流失效时最多重试六次，替代设备需要接受原采样率与声道数。 |
| 后端或设备无法恢复 | 有视频时切到系统时钟继续播放，底层原因保留在诊断日志中。 |

## 验证

在 Dawnsight 根目录执行以下命令。许可检查读取已安装的 Bun 依赖和 Cargo 实际启用的功能。

```sh
bun install --frozen-lockfile
bun run check:licenses
cargo test --locked -p dawnsight-player -p dawnsight-media --tests
```

将 `DAWNSIGHT_EAC3_VIDEO` 指向至少 65 秒的本地 E-AC-3 视频，再执行下列命令。第一项设备测试会在第 50 秒附近以 5% 的播放器音量短暂播放，另一项测试在内存中检查画面、左右声道、跳转和倍速。

```sh
cargo test --locked -p dawnsight-player --lib local_eac3 -- --ignored --test-threads=1 --nocapture
```

维护内核时，在 Alhazen 仓库使用以下命令排除系统编解码器和外部程序的影响。

```sh
cargo test --locked --no-default-features --features native-ac3,native-alac,native-dts,audio-output --lib --test native_ac3 --test native_alac --test native_dts --test audio_tracks --test audio --test late_audio
cargo test --locked --no-default-features --features hls,native-h26x,native-aac,native-ac3 --test hls --test native_h26x
```

## ALAC 和 DTS Core 的范围

### Apple Lossless

内核使用 [alac 0.5.0](https://github.com/ebarnard/alac.rs) 的数据包接口，关闭该库的 MP4 读取功能，继续由 Alhazen 拆包。解码前校验配置，单包最多接受每声道 65,536 个采样。混音器按 WAVE 顺序接收浮点 PCM。

声道布局按 [Apple 的 ALAC 配置说明](https://github.com/macosforge/alac/blob/master/ALACMagicCookieDescription.txt) 识别。支持单声道、双声道及常规 3.0、5.0、5.1、6.1。缺少布局标签时，多声道音轨的实际顺序没有保证，当前假定为 Apple 常用顺序。遇到明确不兼容的布局会拒绝该后端。4.0 中置环绕和 7.1 宽前置布局尚未接入。

- 48 kHz 双声道 M4A 夹具含 6 包、24,000 帧。曾与 Windows Media Foundation 比较，48,000 个 16 位采样值一致。
- 本次另用 alac 0.5.0 自带的 44.1 kHz 合成 M4A 与原始 WAV 比对。16 位、24 位各 604,800 个采样值，差异均为零。此项为本地对照实验。
- 内核自动化测试用 96 kHz、24 位的未压缩 ALAC 元素验证 5.1 声道顺序、正负极值、延迟裁剪、截断包和错误配置。多声道压缩实片仍需扩充。

### DTS Core 和 DTS-HD 兼容播放

[Matroska 音轨映射](https://www.matroska.org/technical/codec_specs.html#a_dts) 用 `A_DTS` 标记带兼容核心的音轨。每包须以一个完整的 16 位大端 DTS Core 帧开始。[oxideav-dts 0.0.5](https://github.com/OxideAV/oxideav-dts) 支持单声道、双单声道、立体声、Lt/Rt、3.0、四声道、5.0 和 5.1。14 位打包、小端帧和独立裸流仍未接入。

- 带兼容核心的 DTS-HD 按 Core 音质播放。音轨信息保留容器声明的声道数和采样率，播放与提取音频按实际解出的 Core 格式处理。例如，容器标注 96 kHz、8 声道时，核心可能只有 48 kHz、5.1 声道。
- 内核按 [ETSI TS 102 114 §7.4](https://www.etsi.org/deliver/etsi_ts/102100_102199/102114/01.05.01_60/ts_102114v010501p.pdf#page=96) 从 Core 声明的末尾检查零填充及最多四个不同索引的扩展子流。短头与长头均检查包边界及头部 CRC。校验通过后跳过扩展负载，保留原时间戳。截断、未知尾部或校验失败的包交给播放器现有错误恢复逻辑。
- 没有兼容核心的 `A_DTS/LOSSLESS`、`A_DTS/EXPRESS` 和仅含扩展的包无法通过本后端播放。未解码 DTS-HD MA 无损层或额外声道。
- [测试样片](../crates/dawnsight-player/tests/fixtures/README.md) 使用 VP9 画面、可解码的六声道 Core 和合成的扩展头。扩展负载是占位数据。测试覆盖双声道输出、倍速、跳转及片段提取。商业 DTS-HD 实片尚未验证。

解码器跨帧保留滤波状态，跳转时清空状态并请求至少 80 毫秒预滚。自动化测试使用六个频率各异的合成测试音，检查声道顺序、连续性、跳转、截断输入。另用上游随包提供的双声道及 5.1 参考 PCM 做本地对照，8 路的波形余弦相似度和均方根比均在六位小数精度下为 1。没有调用外部解码命令。

### 后续验证

[TrueHD](https://docs.rs/truehd/latest/truehd/) 仍处于实验阶段，当前未接入。后续需验证主同步帧、跳转恢复、声道布局和损坏流。

新依赖优先选择 MIT、Apache-2.0 等宽松许可。变更时核对实际依赖树、版本、上游声明及安装包内容，更新 [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md)。软件许可检查不覆盖编解码专利或商标授权。
