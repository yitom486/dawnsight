# dawnsight-media

本地媒体探测、音频分析与截帧均在进程内使用 Alhazen。媒体库、字幕、笔记和 ASR 可以在播放器没有打开文件时调用这些能力。运行时不依赖 FFmpeg 或 ffprobe。

## 探测与选轨

`MediaInspector::inspect` 使用规范化路径、修改时间和文件大小检查进程缓存。需要跳过缓存时使用 `probe_fresh_with`。不支持的容器或编码会返回错误或空结果，调用方可以提示选择外挂字幕。

```rust
use dawnsight_media::{MediaInspector, StreamKind};

let info = MediaInspector::inspect("example.mkv")?;
for track in info.streams.iter().filter(|s| s.kind == StreamKind::Subtitle) {
    println!("#{} {:?} {:?}", track.index, track.language, track.codec_name);
}
```

内嵌文本字幕与音轨切换使用工作区锁定的 [Alhazen](../../../README.md#alhazen-播放内核)。`MediaStream.index` 是所有流中的位置。探测、播放和提取共同使用 [subtitle_slots](./alhazen_probe.rs) 保持音视频位置，并按容器顺序分配字幕位置。提取时使用对应字幕的轨道 ID，避免 MP4 的轨道 ID 排序改变选中的台词。

## 模块分工

| 模块 | 职责 |
| --- | --- |
| [service](./service.rs) | 媒体探测入口与缓存 |
| [alhazen_probe](./alhazen_probe.rs) | 容器、流、章节和字幕元数据 |
| [alhazen_audio](./alhazen_audio.rs) 与 [audio_marks](./audio_marks.rs) | PCM 解码、音频能量与静音分析 |
| [alhazen_video](./alhazen_video/mod.rs) 与 [frame_capture](./frame_capture.rs) | 截图、时间轴缩略图、画面检索、无声 MP4 和 WAV 片段 |
| [siblings](./siblings.rs) | 同目录视频发现和自然排序 |
| [tools](./tools.rs) | 原生探测状态、资源目录和旧测试夹具定位 |

## H.264 与 H.265 离线解码

离线取帧与播放器共用 Alhazen 的解码器注册表。平台解码器打开失败时，注册表可以直接选用内置的 Rust 解码器。若打开成功后在输出首帧前报错，或读到文件末尾仍无画面，[启动回退](./alhazen_video/fallback.rs)会把已缓存的压缩包交给软件解码器重试一次。

缓存上限为 32 个包、总计 8 MiB。任一上限被超过或首帧已经交付，当前会话即停止缓存和重试，避免重复输出。跳转时会丢弃旧位置的缓存。

## 音视频片段

[视频](./alhazen_video/clip.rs)与[音频](./alhazen_audio.rs)只采集半开区间 `[start_ms, end_ms)` 内的数据。视频按解码帧的实际时间戳采样并编码为无声 H.264 MP4。第一帧晚于起点时保留开头的空档，无法确认尾部覆盖时拒绝输出。部分可变帧率视频可能因此无法截取。

音轨按源采样率选取区间内的样本，再混声并重采样为 16 kHz 单声道 WAV。解码数据不足或存在时间断点时返回错误。不支持 MP3 编码。
