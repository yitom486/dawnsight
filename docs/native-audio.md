# Dawnsight 原生音频

## 当前构建

工作区固定引用 [Dawnsight 的 Alhazen 分支提交](https://github.com/yitom486/alhazen-core/commit/716bd03892ac001119db8a31a598f194e1b3672f)。Cargo 按提交拉取源码，构建使用 Rust 1.95 或以上版本。应用不启用 `ffmpeg-cli`。原生音频和视频后端由工作区显式启用，即使没有可用的硬件解码器，HLS 中的 AVC 和 HEVC 也可以走软件解码。

| 情况 | 播放行为 |
| --- | --- |
| 系统无法打开 AC-3 / E-AC-3 | 尝试内置 Rust 解码器。多声道按 WAVE 顺序交给混音器，双声道输出保留中置对白。 |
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
cargo test --locked --no-default-features --features native-ac3,audio-output --lib --test native_ac3 --test audio_tracks --test audio --test late_audio
cargo test --locked --no-default-features --features hls,native-h26x,native-aac,native-ac3 --test hls --test native_h26x
```

## 后续格式评估

以下是候选库的独立验证结果。当前应用尚未启用这些新增后端。

| 格式 | 结果 | 接入前需要验证 |
| --- | --- | --- |
| ALAC | 对 [alac.m4a 样本](https://github.com/yitom486/alhazen-core/blob/716bd03892ac001119db8a31a598f194e1b3672f/tests/fixtures/alac.m4a) 使用同一 MP4 解复用器和 24 字节配置。[alac 0.5.0](https://github.com/ebarnard/alac.rs) 关闭默认功能后解出 6 包、每声道 24,000 个采样，48 kHz、16 位、双声道。与 Windows Media Foundation 的解码结果转换到相同的 16 位表示后，48,000 个采样值逐一匹配。[oximedia-codec](https://docs.rs/oximedia-codec/latest/oximedia_codec/alac/) 0.2.1 的 ALAC 实现在同一输入上 6 包均报告截断。 | 优先评估 alac 的数据包接口。补齐 24 位与多声道的逐样本比对、跳转和损坏输入检查，限制配置声明的缓冲区长度。 |
| DTS Core | [oxideav-dts](https://github.com/OxideAV/oxideav-dts) 0.0.5 的四组独立测试共 19 项通过，覆盖参考 PCM、5.1 低频声道、编码往返与联合声道。 | 先验证 Matroska 的 A_DTS 音轨识别、采样格式、声道顺序和跳转预滚。DTS-HD 的无损扩展不在本轮范围。 |
| TrueHD | [truehd](https://docs.rs/truehd/latest/truehd/) 的作者明确提示该项目仍处于实验阶段。 | 暂不用于默认播放。后续需验证主同步帧、跳转恢复、声道布局和损坏流。 |

新依赖优先选择 MIT、Apache-2.0 等宽松许可。变更时核对实际依赖树、版本、上游声明及安装包内容，更新 [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md)。软件许可检查不覆盖编解码专利或商标授权。
