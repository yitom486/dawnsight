# Dawnsight — AI Video Reader

> [下载 Dawnsight 0.6.6](https://github.com/yitom486/dawnsight/releases/tag/v0.6.6) · Windows x64 / Linux x64
>
> 聊天卡片在内容修正后可恢复已填选项，上翻聊天记录时会保留阅读位置。回看旧回答时，仍沿用提问时的播放位置与防剧透范围。

Dawnsight 是一款桌面端 AI 视频阅读器。

当前开发分支的 Dawnsight 自有代码采用 [Apache-2.0](LICENSE)。历史版本沿用各自发布时的许可证。第三方组件的授权与源码见[第三方声明](THIRD_PARTY_NOTICES.md)。

它把“播放视频”和“阅读视频内容”放在同一个工作流里：你可以观看本地或在线媒体，打开可检索的字幕文稿，按时间点记录笔记，再在需要时让 AI 基于实际观看进度、字幕台词、画面和剧情档案回答问题。

Dawnsight 的基础体验以本地为主：播放、字幕、离线检索和笔记不依赖 AI；AI、在线媒体解析和语音转写都是可选能力，按需启用。

安装包发布在 [Dawnsight Releases](https://github.com/yitom486/dawnsight/releases)。版本变更见 [CHANGELOG.md](CHANGELOG.md)，产品路线见 [ROADMAP.md](ROADMAP.md)。

[第一次使用 Dawnsight](./docs/user-guide/README.md) · [跟着文稿看视频](./docs/user-guide/start.md) · [保存和导出笔记](./docs/user-guide/notes.md)

## 主要能力

### 像阅读一样观看视频

- 使用基于 Alhazen 的 [dawnsight-engine](https://crates.io/crates/dawnsight-engine) 原生播放，支持暂停、跳转、调速、音量和外挂文本字幕。支持切换内嵌文本字幕与音轨。
- 在观影、阅读和 AI 对话之间切换。宽窗口可以并排查看视频、文稿和对话。在时间轴中搜索台词、浏览章节和笔记，点选结果即可跳转。
- 播放、进度和音量保持在同一行，拖动分隔条时播放栏会随视频区域宽度调整。
- 在支持画面下置的窗口播放本地视频时，悬停或拖动进度条可预览最多五张画面。默认只预览正片位置及以前的画面，预览不会增加已看记录。需要查看后续内容时可在时间轴中打开「显示后续」。
- 支持本地视频，也可按需用 `yt-dlp` 解析在线视频。HTTP(S) 直链支持音视频合一或分开传输。切换清晰度时，原视频继续播放或保持暂停。新画质验证失败时保留原画质。
- 播放直链时可分别使用视频和音频的 `User-Agent` 与 `Referer`。浏览器登录态仅供解析使用。若直链也需要登录，可导入 Netscape 格式的 `cookies.txt`。播放器仅向原页面主机及其子域的 HTTPS 直链发送匹配的 Cookie。
- 可播放无需额外请求头的公开 HLS（`.m3u8`）。0.6.1 在 macOS 上对小尺寸 VP9 视频优先使用软件解码，修复首帧加载失败的问题。暂不支持直接读取 DASH 清单（`.mpd`）或分段下载描述。
- 自动识别同目录及媒体库中的分集，方便连续观看。
- 支持全屏 AI 侧栏：点击顶部星形按钮开关对话、拖动分隔条调节宽度，窗口与全屏模式分别记忆宽度，按 `Esc` 优先收起对话。

### 字幕文稿、章节与本地字幕库

- 播放 ASS、SSA 字幕时默认保留原始样式，按需读取 MKV 内嵌字体。若字体或特效显示不理想，可在字幕外观菜单关闭「使用 ASS 原始样式」，切换到统一的文本样式。
- 将内嵌字幕、外挂字幕和在线字幕统一为可检索文稿，点击台词即可跳转到对应时间点，支持跟随播放或独立浏览。
- 提供本地前集字幕库：可在「剧情档案 → 字幕库」选择前集和对应字幕轨导入本机保存与检索，支持跨行搜索、多关键词检索、展开上下文，以及联查人物别名和剧情标题；导入不会增加观看记录。
- 支持容器与在线真实章节导航；无内置章节时，可按需触发 AI 语义分段（结合字幕与按需截帧）。
- 字幕不可用时，可按需使用本地 Whisper 语音转写生成文稿。

### 防剧透已看问答与原片回看

- 在「设置 → AI 与自动化 → 普通问答防剧透范围」选择预读上限。极严格只查到提问位置，严格、标准（默认）、宽松分别最多向后查 30 秒、4 分钟、10 分钟，均止于本集片尾。本集自由可查整集及前集，完全开放可查全剧。
- 设置对新提交的问题生效。已排队的问题保留提交时的范围。收紧范围不会清除历史对话，建议在看过剧透后新建对话。此设置不授予截图或发送原始音视频的权限。只想查实际看过的内容时，请选「已看问答」。
- 本地视频记录实际观看区间：已看问答严格模式只提供提问位置之前完整看过的台词，二刷模式可检索已看过的后续片段，拖动跳过和单独回看不会扩大正片观看范围。
- 支持在已看范围内离线搜索原话、翻页和回看，无需调用 AI；使用 AI 问答时，助手可按需搜索首批候选以外的台词并查看同集连续观看区间内的上下文。
- 回答中的原句引用与章节证据卡支持点选回看单段，或按引用顺序连续回看所选本地剧集，结束后返回正片；生成回答不自动播放，手动拖动或切集后由用户接管。

### 剧情档案与时间点笔记

- 剧情档案按观看进度整理人物、关系、时间线、伏笔与角色知情时间，点击证据即可跳播核对原片；用户确认或修正的条目受保护，不会被后续自动写入覆盖。
- 主聊天与章节分析共享同一部剧的剧情记忆；支持按需选择模型、剧集和字幕轨对前集字幕发起 AI 补录，中断后已完成的集数会保留。
- 个人时间点笔记独立保存，支持保存台词引用和关键画面、从笔记跳回原片，并导出为 Markdown。

### 可选的多 Agent 对话与画面核对

- 在「剧情档案」开启本片陪看，可以只在自己提问时调用助手，也可以定时获取提示。提醒和追问共用次数上限，点「查看原句」可以核对台词。
- 普通对话可切换助手，分别保留草稿和消息队列。已发出的请求可能在后台继续运行和计费。
- 点击麦克风可在本机转写语音，编辑文字后再发送。助手支持音频时也可选择录制原声、试听并确认发送。
- 在输入栏的「画面提问」中分析刚才的画面或查找相似画面。没有硬件解码器时可用 CPU 取图。兼容的 GPU 可通过 `DAWNSIGHT_VISUAL_CACHE=1` 开启短时画面缓存，默认关闭。
- 只有主动发起会话或任务时才按需启动 ACP Agent，不影响普通播放与阅读。
- 支持 ChatGPT/Codex、Claude、Gemini、Copilot、OpenCode、Cursor、DeepSeek、agy 及自定义命令共 9 种画像，各画像独立保存会话记忆。
- 按运行时能力提供流式交互卡片（含 `VideoMoment` 与 `FrameStrip`）、模型思考档位、额度查询、表单提问与生成途中文字纠偏；断线重连优先恢复原会话，失败时明确提示新开会话。
- 画面核对使用已授权区间内的原生截帧与字幕。音频片段输出 16 kHz 单声道 WAV。允许发送片段并开启识图后，助手可在提问位置前截取本地无声 MP4，声音需单独请求 WAV。

### 媒体库、在线能力与自动更新

- 为自选目录建立本地媒体库，识别电影、剧集和分集关系，并可选用 TMDB、Wikipedia 补充作品资料。
- 可选使用 `yt-dlp` 解析在线视频或本地 Whisper 进行语音转写；所有能力都不会改写原始视频文件，网络服务与凭证只在相关功能启用时使用。
- 内置应用内自动更新与跨平台 FastCDC `.blockmap` 增量更新，启动后静默检查并在「关于 Dawnsight」中查看说明与一键安装。

## 适合怎样的使用方式

Dawnsight 特别适合以下场景：

- 看课程、访谈、纪录片时，需要边看边查台词和章节；
- 学习外语时，对照字幕、定位句子并保存例句；
- 观看长视频或系列内容时，希望持续积累带时间点的个人笔记；
- 追长剧或重温多集剧情时，希望在不被剧透的前提下检索已看台词、核对原片并查阅剧情档案；
- 希望 AI 理解“正在看的这一段”，而不是把整部视频手动复制到聊天窗口。

## 安装与开始使用

1. 打开 [Dawnsight 最新正式版](https://github.com/yitom486/dawnsight/releases/latest)。
2. Windows x64 选择 EXE 或 MSI，Linux x64 选择 AppImage、deb 或 rpm。0.6.6 发布时没有通过完整验证的 macOS 安装包，Apple 芯片的 Mac 可使用 [0.6.4 的 DMG](https://github.com/yitom486/dawnsight/releases/tag/v0.6.4)。Linux 安装包使用 Ubuntu 24.04 构建，需要 glibc 2.39 或更高版本。已安装的用户也可以在应用内检查更新。
3. 安装后打开 Dawnsight，选择本地视频即可开始播放和阅读。

终端用户不需要安装 Bun、Node、pnpm、Rust 或 Whisper，就可以播放视频、阅读字幕和记录笔记。可选的 AI、在线视频和语音转写能力会在使用时单独检查相应配置。0.6.6 沿用自 0.5.5 起的 SQLite 架构版本 12。从 0.5.1 或更早版本升级时，如需保留回退可能，请先退出旧版应用并备份媒体库数据。

## 项目状态

`0.6.6` 内置 AC-3、E-AC-3 和 ALAC 解码，支持播放 MKV 中的 DTS 核心音轨。如果默认 TrueHD 音轨无法解码，播放器会尝试其他可播放的音轨。只有 TrueHD 音轨的影片仍可能无声。

应用支持 [ASS 原始样式和 MKV 内嵌字体](docs/native-ass.md) 及六档防剧透设置。网盘、WebDAV 与云端 NAS 播放计划在 `0.7.0` 推进。

请以 [ROADMAP.md](ROADMAP.md) 了解阶段目标，以发布页和 [CHANGELOG.md](CHANGELOG.md) 了解具体版本变化。

## 从源码运行

这一部分面向开发者，不是终端用户的安装要求。仓库使用 Bun 管理前端工作区，Rust 用于桌面端后端。

### 编译环境

- Bun 1.3.14。
- Rust stable。Windows 还需 MSVC C++ Build Tools 和可在终端执行的 NASM（用 `nasm -v` 检查）。
- 对应平台的 WebView 运行时。
- 对应平台的编译工具与音频开发库，见 [CI 原生构建环境](.github/actions/setup-native-tools/action.yml)。播放、媒体探测和截帧无需安装外部媒体工具。

```powershell
bun install --frozen-lockfile
bun run tauri dev
```

### Alhazen 播放内核

工作区固定使用 [dawnsight-engine 0.1.0](https://crates.io/crates/dawnsight-engine/0.1.0)，需要 Rust 1.95 或更新版本。Cargo 首次构建会从 crates.io 下载锁定版本并校验包内容，无需另行克隆播放内核。

平台不支持 AC-3、E-AC-3 或 ALAC 时，播放器可使用内置 Rust 解码器。Matroska 支持大端 DTS Core，包括 5.1 声道。带兼容核心的 DTS-HD 音轨按 Core 音质播放，暂不解码无损扩展。打开文件时优先选择可播放的默认音轨。Matroska 默认 TrueHD 轨无法解码时，播放器会尝试其他默认轨，再优先尝试同语言的独立 AC-3 或 E-AC-3。直接解码 TrueHD 需在构建时启用 [实验选项](docs/native-audio.md#matroska-truehd)，目前只输出单声道或双声道。播放中连续三次解码出错，会在同一音轨尝试下一个解码器。输出设备失效后，播放器尝试重新打开能接受当前采样率和声道数的默认设备。无法恢复时，视频仍会继续播放。

音频兼容范围、回归命令和后续格式的验证结果见[原生音频说明](docs/native-audio.md)。

`cargo test --locked -p dawnsight-player --lib audio_tests` 使用合成音频验证双声道输出、变速和跳转。若要验证本地视频，将 `DAWNSIGHT_EAC3_VIDEO` 设为包含 E-AC-3 音轨且至少 65 秒的视频路径，再运行 `cargo test --locked -p dawnsight-player --lib local_eac3 -- --ignored --test-threads=1`。其中一项测试会通过默认设备短暂播放，播放器音量为 5%。

本地 MKV 缺少 Cues 索引时，播放器会在跳转时记录已验证的关键帧位置。第一次跳到尚未扫描的位置，仍需读取沿途各个数据块的头部。MP4 在首次跳转时建立视频关键帧索引。对于有时间戳索引的 H.264 和 HEVC 视频，原生软解和 NVDEC 会保留解码所需的参考帧，跳过目标画面之前不需要的图像转换或显存读回。

播放和离线截帧优先使用平台解码器。平台缺少可用的 H.264 或 H.265 解码器时，内置的纯 Rust 解码器可以接手。已用样片验证 H.264 High 10、HEVC Main、Main 10 和 4:4:4。软件解码速度取决于 CPU、分辨率和码流复杂度，不能保证所有设备都能实时播放 4K。公开分发前需单独核对目标地区的编解码专利授权。

```sh
cargo test --locked -p dawnsight-media -p dawnsight-subtitle -p dawnsight-player --tests
```

Windows 按窗口客户区的物理像素确定视频位置。实机验收时请切换全屏、缩放比例和侧栏宽度，核对画面与播放区域边界。

macOS 的透明 WebView 使用 Tauri 的 `macos-private-api` 和 `app.macOSPrivateApi`。当前配置用于 GitHub 直接分发，不适用于 Mac App Store 提交。

Linux 优先尝试导入单对象、线性布局的 SDR NV12 或 P010 DMA-BUF。NVIDIA 设备还可使用 Vulkan 导出的 OPAQUE_FD 与 CUDA 共享显存，要求两者位于同一 GPU 并支持外部时间线信号量。该路径将解码画面在 GPU 内复制到共享缓冲区。设置 `DAWNSIGHT_DISABLE_NVDEC_INTEROP=1` 可单独关闭它。

日志 `Vulkan DMA-BUF capability check` 只说明可用能力。首次实际提交后会记录 `DMA-BUF picture presented` 或 `NVDEC Vulkan shared picture presented`，正常退出时可查看 `GPU presentation totals`。

设备不支持或拒绝导入时继续使用 YUV/BGRA。Linux 呈现器对 PQ 和 HLG 画面保留原始采样精度，使用 Alhazen 做色调映射后再上传 SDR 画面。可在启动前设置 `DAWNSIGHT_DISABLE_DMABUF=1` 强制使用纹理上传。

### 常用检查

```powershell
bun run lint:all
bun run check:licenses
bun run test
bun run check:rust
```

安装依赖后，`bun run check:licenses` 核对两份锁文件、本机 Cargo 依赖树和 Bun 已安装包的许可声明。可追加 Rust 目标三元组，例如 `bun run check:licenses x86_64-pc-windows-msvc`。前端仍检查本机安装的包。Vite 声明了可选的 Lightning CSS 对等依赖，检查以实际解析的包为准。升级 Tauri 时请复核 [HTML 处理范围](crates/tauri-dom/README.md)和[目录解析补丁](vendor/dirs-sys/README.md)。发布前还须核对实际安装包及随附声明。

Windows 播放验收运行 `node scripts/test-playback-fixture.mjs`。它验证 Alhazen 后端初始化，分别从本地文件和本机 HTTP 服务播放 VP9 WebM、H.264 High 10 MKV 和 HEVC Main 10 MP4，检查画面与播放进度。手动触发 CI 可另测公开视频的 `yt-dlp` 解析与播放。真实窗口绘制仍须用安装包测试。

更详细的架构约束、错误处理规则和迁移计划请阅读 [AGENTS.md](AGENTS.md)、[ARCHITECTURE.md](ARCHITECTURE.md) 以及 [ROADMAP.md](ROADMAP.md)。各 Rust 领域 crate 的实现说明位于对应 `crates/*/src/README.md`。

## 隐私与本地数据

- 本地播放、字幕阅读和笔记可以离线使用。
- 凭证不会写入项目文件、媒体库索引或 AI prompt。
- 原始视频文件不会被 Dawnsight 重命名或改写。
- 请勿提交个人视频、笔记、Cookie、模型密钥、`.env` 或本地 native 二进制。

## 参与项目

欢迎通过 Issue 或 Pull Request 反馈问题和提出改进建议。提交代码前，请先阅读 [AGENTS.md](AGENTS.md) 中的架构边界、错误处理和测试要求。
