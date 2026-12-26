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

内嵌文本字幕与音轨切换需要[本地联调配置](../../../README.md#本地联调-alhazen)。`MediaStream.index` 是所有流中的位置。探测、播放和提取共同使用 [subtitle_slots](./alhazen_probe.rs) 保持音视频位置，并按容器顺序分配字幕位置。提取时使用对应字幕的轨道 ID，避免 MP4 的轨道 ID 排序改变选中的台词。

## 模块分工

| 模块 | 职责 |
| --- | --- |
| [service](./service.rs) | 媒体探测入口与缓存 |
| [alhazen_probe](./alhazen_probe.rs) | 容器、流、章节和字幕元数据 |
| [alhazen_audio](./alhazen_audio.rs) 与 [audio_marks](./audio_marks.rs) | PCM 解码、音频能量与静音分析 |
| [alhazen_video](./alhazen_video/mod.rs) 与 [frame_capture](./frame_capture.rs) | 截图、时间轴缩略图、画面检索和 WAV 片段 |
| [siblings](./siblings.rs) | 同目录视频发现和自然排序 |
| [tools](./tools.rs) | 原生探测状态、资源目录和旧测试夹具定位 |

目前不提供 MP3 与 MP4 片段编码。旧探测器仅在单元测试中编译。
