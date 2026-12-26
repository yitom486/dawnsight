# 可选的本地测试工具

Dawnsight 使用 Alhazen 播放、探测、提取字幕和截帧。安装包和更新包均不携带 FFmpeg、ffprobe 或它们的运行库。

少数旧测试和开发脚本可以使用开发者自行安装的 FFmpeg 和 ffprobe 生成或验证测试媒体。章节夹具脚本支持 `--ffmpeg` 和 `--ffprobe`。此目录仅作兼容旧测试的本地查找位置，请勿提交二进制文件。

复现 v0.5.5 的发行包时，请查阅当时的[版本和校验值](https://github.com/yitom486/dawnsight/blob/v0.5.5/apps/desktop/src-tauri/native/ffmpeg/VERSION)、[构建脚本](https://github.com/yitom486/dawnsight/tree/v0.5.5/.github/actions/setup-native-tools)及[第三方声明](../../../../../THIRD_PARTY_NOTICES.md)。
