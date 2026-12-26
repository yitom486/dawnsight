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

## 其他样片

- `tracks.mkv` 与 `tracks.mp4` 的序号 1 和 2 在前一秒分别显示 First 和 Second。MKV 另含位图轨，用来验证选错轨时原先的字幕仍在。
- `seek.webm` 时长 2 秒，配套 SRT、WebVTT 和 ASS。选择 `seek.srt` 后，1.30 秒显示两句，1.50 秒只剩一句，0.75 秒没有字幕。

## 重新生成

在本目录编译 `make_dual.rs`。生成器仅使用 Rust 标准库及本目录固定的 `seek.webm`。以下命令生成一份新文件并与样片比较。

```bash
rustc --edition=2021 make_dual.rs -o /tmp/dawnsight-make-dual
/tmp/dawnsight-make-dual > /tmp/dawnsight-dual-audio.mkv
cmp dual-audio.mkv /tmp/dawnsight-dual-audio.mkv
```
