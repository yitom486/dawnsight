# FFmpeg / ffprobe（项目本地，不入库）

各平台安装包都携带本地 FFmpeg/ffprobe，给媒体探测与字幕抽出使用；不要要求用户
另行安装到系统 PATH。

## 当前版本

- Windows x64 采用 [GyanD 9.1 essentials](https://github.com/GyanD/codexffmpeg/releases/tag/9.1)。
- macOS 采用 [Martin Riedl](https://ffmpeg.martin-riedl.de/) 的 9.0.2 构建，按架构校验两份工具。
- Linux 通过 `.github/actions/setup-native-tools/build-ffmpeg.sh` 从 FFmpeg 9.0.3 源码构建。源码与 Windows、macOS 压缩包的 SHA-256 固定在 VERSION。
- 在仓库根目录执行 `node .github/actions/setup-native-tools/check-ffmpeg.mjs` 检查版本、授权输出和编码器。缓存命中也必须执行。不得分发带有 `--enable-nonfree` 的二进制文件。

构建前由 `.github/actions/setup-native-tools/action.yml` 准备并放入本目录；原件不入库。
Tauri bundle 再将它们复制到安装包的 `resources/ffmpeg/`。

## 用途

| 工具 | 使用场景 | 用途 |
|------|-------|------|
| ffprobe | 媒体探测 | 容器/流元数据 JSON |
| ffmpeg | 字幕处理 | 抽出文本字幕轨 → SRT/ASS |

## 重装

见历史脚本或：

```powershell
# 假设 zip 已在 %TEMP%\dawnsight-ffmpeg\ffmpeg-essentials.zip
$extract = "$env:TEMP\dawnsight-ffmpeg\extract"
$dest = "$PSScriptRoot"
tar.exe -xf "$env:TEMP\dawnsight-ffmpeg\ffmpeg-essentials.zip" -C $extract
Copy-Item -Force (Get-ChildItem $extract -Recurse -Filter ffprobe.exe | Select -First 1).FullName "$dest\ffprobe.exe"
Copy-Item -Force (Get-ChildItem $extract -Recurse -Filter ffmpeg.exe | Select -First 1).FullName "$dest\ffmpeg.exe"
```
