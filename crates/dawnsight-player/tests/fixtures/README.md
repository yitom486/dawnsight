# Dawnsight 本地播放样片

先把系统音量调低。使用立体声耳机或左右声道分开的扬声器时，切轨的差异最明显。样片中的脉冲用于测试，单声道设备也可通过音高区分。

## 双音轨和双字幕

打开 `dual-audio.mkv`。这段 12 秒的小视频循环使用 `seek.webm` 的 64 × 48 VP9 测试画面，两条 PCM 音轨均为 8 kHz、16 位立体声。每秒前 0.4 秒有测试脉冲，随后静音 0.6 秒。容器故意把音轨和字幕交错排列，轨道 ID 也不按数字排序。

| 全流序号 | 轨道 ID | 内容 |
|---|---|---|
| 0 | 1 | VP9 测试画面 |
| 1 | 42 | 默认音轨，左声道 440 Hz |
| 2 | 5 | 中文字幕 |
| 3 | 7 | 第二音轨，右声道 880 Hz |
| 4 | 19 | 英文字幕 |

1. 选择中文字幕并播放。默认音轨应从左侧发声。改选第二音轨，下一次脉冲应从右侧发声。
2. 暂停在 2.25 秒。字幕应为「中文 · 第 2 段」。切换音轨，检查时间和暂停状态是否保持。切换英文字幕，应显示「English · Part 2」。
3. 跳到 1.85 秒，应没有字幕。跳到 10.25 秒，应显示「English · Part 6」。切回默认音轨并播放，声音应回到左侧。
4. 关闭字幕，音轨应保持不变。

## 带 DTS-HD 扩展头的兼容播放

`dts_hd_core.mkv` 复用 `seek.webm` 的两张 VP9 关键帧和 `dts_core_51.mka` 的 72 个音频包。视频关键帧与原 MKA 的簇均相隔 128 毫秒，跳转后能从同一位置恢复滤波状态。每包追加 32 字节的合成 ExSS 头和 32 字节占位负载。该样片仅验证 Core 兼容路径，不能用于验证高清音频扩展的解码质量。

容器标注 96 kHz、8 声道。播放应有画面和左右声道信号。提取 0–200 毫秒及 450–650 毫秒的单声道 WAV，均应与 48 kHz、5.1 声道的原 MKA 提取结果逐字节一致。

## 其他样片

- `alac.m4a` 和 `dts_core_51.mka` 取自 [Alhazen 测试集](https://github.com/yitom486/alhazen-core/tree/8a6c7244bf955dcaae41d8aa9d537ae79b3adc81/tests/fixtures)，采用 Apache-2.0，见 [NOTICE](../../../../licenses/alhazen-core-NOTICE.txt)。前者是 48 kHz 双声道 ALAC，后者为 Rust 编码的 48 kHz DTS Core 六声道测试音。播放器检查前后跳转和倍速下的双声道输出，媒体测试检查音轨识别和提取 200 毫秒的 16 kHz 单声道 WAV。

- `eac3_51.mkv` 来自 [Alhazen 测试集](https://github.com/yitom486/alhazen-core/blob/61a26238c5e98d27111994c2acfde4fc4c0d75e9/tests/fixtures/eac3_51.mkv)，采用 Apache-2.0，见 [NOTICE](../../../../licenses/alhazen-core-NOTICE.txt)。它包含六个不同频率的合成测试音。播放测试验证变速和前后跳转后双声道均有输出。

- `h264_10bit.mkv`（H.264 High 10）与 `hevc_10bit.mp4`（HEVC Main 10）均为 320 × 240、每秒 30 帧的 1 秒无声测试图。播放测试检查暂停状态下的首帧、前跳和回退，离线测试还使用 HEVC 样片验证末帧。两份文件原样取自 [Alhazen 测试集](https://github.com/yitom486/alhazen-core/tree/d7ec2bea92af9fee0b65805f7ff04b7b80c2761b/tests/fixtures)，遵循 Apache-2.0，见 [NOTICE](../../../../licenses/alhazen-core-NOTICE.txt)。
- `tracks.mkv` 与 `tracks.mp4` 的序号 1 和 2 在前一秒分别显示 First 和 Second。MKV 另含位图轨，用来验证选错轨时原先的字幕仍在。
- `seek.webm` 时长 2 秒，配套 SRT、WebVTT 和 ASS。选择 `seek.srt` 后，1.30 秒显示两句，1.50 秒只剩一句，0.75 秒没有字幕。

## TrueHD 双音轨

`truehd_compat.mkv` 是 1 秒的 VP9 测试画面，轨 2 为默认 TrueHD，轨 3 为 `eac3_51.mkv` 中的六声道测试音。两轨均标记为 `eng`，信号内容不同，便于检查有无错误替换。默认版播放轨 3，启用实验功能后播放轨 2。

`truehd-diagnostic.bin` 取自 [truehd 0.9.0 的 EXAMPLE_DATA](https://docs.rs/truehd/0.9.0/src/truehd/process/mod.rs.html)，去掉前 16 字节，保留 84 字节的主同步单元和 20 字节的后续单元。Copyright 2025–2026 Rainbaby，采用 [Apache-2.0](../../../../LICENSE)，见 [NOTICE](../../../../licenses/alhazen-core-NOTICE.txt)。生成器将这两个单元重复 600 次并设置容器时间戳。内部时间信息也随之重复，不能作为真实连续码流的一致性测试。

## 重新生成

在本目录编译 `make_dual.rs`。生成器仅使用 Rust 标准库及本目录的固定输入。以下命令生成一份新文件并与样片比较。

```bash
rustc --edition=2021 make_dual.rs -o /tmp/dawnsight-make-dual
/tmp/dawnsight-make-dual > /tmp/dawnsight-dual-audio.mkv
cmp dual-audio.mkv /tmp/dawnsight-dual-audio.mkv
/tmp/dawnsight-make-dual --dts-hd > /tmp/dawnsight-dts-hd.mkv
cmp dts_hd_core.mkv /tmp/dawnsight-dts-hd.mkv
/tmp/dawnsight-make-dual --truehd > /tmp/dawnsight-truehd.mkv
cmp truehd_compat.mkv /tmp/dawnsight-truehd.mkv
```
