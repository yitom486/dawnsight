# 桌面端 ASS 播放与回归测试

字幕外观菜单默认启用「使用 ASS 原始样式」。关闭后使用播放器的普通文本样式，适合需要统一调整字号、背景与位置，或遇到字体和特效不兼容时使用。SRT、WebVTT 沿用普通文本显示。

## 播放链路

- 本地 MKV 选轨时，在已有解复用过程中保留选中轨道的 CodecPrivate 和带时间戳的包。外挂脚本复用读入的字节。提取、搜索和 AI 仍读取原有纯文本时间轴，字体与像素留在本机原生进程中。
- 播放器按媒体位置减去字幕延迟取样。正延迟尚未到达时不显示，负延迟提前显示。使用左闭右开区间。MKV 优先采用包时长，缺失时取严格晚于当前时间的下一起点。没有可用终点的包不猜测时长。跨集回看保持既有身份校验与零偏移策略。
- 原生画面可用时按需启动一个字幕工作线程。它使用 subrs-core 解析、排版和 CPU 光栅化。提交端只保留最新请求和结果，复用静态区间，动画按媒体时间相差至少 16 ms 请求更新，相差超过 100 ms 的旧动画结果不可用。这是结果有效性规则，不能保证渲染帧率或端到端延迟。
- wgpu 在最终展示时按视频视口和黑边合成预乘透明度的局部纹理。暂停时也可单独刷新。视频历史与取证读回使用干净画面。只有当前会话、尺寸和时间范围的位图成功提交后才通知前端隐藏备用层。切轨、拖动、跳转、调整偏移、禁用或换片使旧结果失效。
- 加载中、无可用位图、无法提交或时间轴不一致时，先使用核心库给出的结构化样式，样式不完整则整帧回退到普通文本。旧编码交给核心库识别。没有文本的纯绘图在降级时可能消失。缺字时由字体库尝试替代字体，无法保证所有字体或复杂特效与其他渲染器逐像素一致。

## 资源与兼容性边界

额外保留的脚本数据最多 8 MiB 和 50,000 个包，原生解析最多 50,000 条事件、1,024 个样式和 64 条并发事件。光栅画布按视频宽高比适配 1920 × 1080。以上是单项预算，不代表进程内存上限。后台线程不能强制中断已进入的系统调用。

MKV 字体通过 SeekHead 或有限的段级探测定位，跳过音视频载荷，不将附件名作为路径，不安装字体。识别 TrueType、OpenType 与集合签名，最多跟随 4 个索引头、检查 64 个段级元素和 4,096 个元素头，读取最多 16 个字体附件，单个 24 MiB，累计 48 MiB。无索引且附件在探测范围之外时使用其他可用字体。遇到超限、截断或无效的附件允许跳过。

## 可复现检查

先按仓库说明安装桌面构建依赖和 bun 依赖。以下命令从仓库根目录执行。生成夹具需要 FFmpeg 和 DejaVu Sans，可用 FONT 指定字体路径。第二个附件是普通文本，用于验证过滤逻辑。临时生成的 MKV 与字体不入库。

```bash
set -eu
export DAWNSIGHT_ASS_FIXTURE="$(mktemp -d)/font.mkv"
FONT="${FONT:-/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf}"
D=crates/dawnsight-player/tests/fixtures
ffmpeg -hide_banner -v error -nostdin -n \
  -i "$D/seek.webm" -i "$D/native.ass" -i "$D/seek.srt" \
  -map 0:v -map 1:s -map 2:s -c copy \
  -attach "$FONT" -metadata:s:t:0 mimetype=application/x-truetype-font \
  -metadata:s:t:0 filename=custom.ttf \
  -attach Cargo.toml -metadata:s:t:1 mimetype=text/plain "$DAWNSIGHT_ASS_FIXTURE"
cargo test --locked -p dawnsight-media -p dawnsight-player -p dawnsight-subtitle --lib --tests
cargo test --locked -p dawnsight-player --lib alhazen_backend::ass:: -- --include-ignored --test-threads=1
cargo test --locked -p dawnsight-app --lib ass_overlay_uploads
# 需要可用的 Vulkan 软件设备，例如 Linux 上的 Mesa lavapipe
cargo test --locked -p dawnsight-app --lib software_ass_crop -- --ignored --test-threads=1
bun run lint:all
bun run test
bun run build
bun run check:licenses
```

验收时，禁用系统字体扫描的测试应只读到一个附件字体并能解析其字形。内嵌与外挂脚本在首帧应产生相同的位图，移动、重叠及绘图测试均应通过。反复切换 ASS 与 SRT 不得复用前一轨道的确认状态。像素检查应只改变视频画面指定区域，允许每个颜色通道相差 1，清除后读回应与原图完全一致。

## 中日韩字体集合与非 ASCII 路径

在 Linux 上安装 Noto Sans CJK 后，从仓库根目录运行以下附加测试。容器只有一个 TTC 附件和一个普通文本附件。禁用系统字体扫描的检查应能选中四个不同字面并找到对应字形。随后通过播放器加载混排字幕，比较内嵌轨与外挂脚本产生的位图。

```bash
set -eu
export DAWNSIGHT_CJK_DIR="$(mktemp -d)"
D=crates/dawnsight-player/tests/fixtures
TTC="${TTC:-/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc}"
sed -e 's/DejaVu Sans/Noto Sans CJK SC/' -e 's/First, line/杭州，字幕測試/' -e 's/Second/東京駅・한국어/' \
  "$D/native.ass" >"$DAWNSIGHT_CJK_DIR/多言語.ass"
ffmpeg -hide_banner -v error -nostdin -n -i "$D/seek.webm" \
  -i "$DAWNSIGHT_CJK_DIR/多言語.ass" -i "$D/seek.srt" \
  -map 0:v -map 1:s -map 2:s -c copy \
  -attach "$TTC" -metadata:s:t:0 mimetype=font/collection -metadata:s:t:0 filename=movie.ttc \
  -attach Cargo.toml -metadata:s:t:1 mimetype=text/plain "$DAWNSIGHT_CJK_DIR/多言語.mkv"
cargo test --locked -p dawnsight-player --test native_ass -- --ignored
```

真机补测建议在 Windows、Linux 和 macOS 分别检查窗口缩放、全屏黑边、高 DPI、暂停切轨、正负延迟、变速、连续拖动与跨集回看。使用含中日文、繁体字、字体集合和卡拉 OK 的授权样本核对缺字与特效。自动化无窗口测试不覆盖系统窗口合成、真实声卡、不同显卡驱动或所有字体组合。
