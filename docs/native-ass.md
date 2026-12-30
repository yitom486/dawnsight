# 桌面端 ASS 播放与回归测试

字幕外观菜单默认启用「使用 ASS 原始样式」。关闭后使用播放器的普通文本样式，适合需要统一调整字号、背景与位置，或遇到字体和特效不兼容时使用。SRT、WebVTT 沿用普通文本显示。

## 播放链路

- 本地选轨按播放器的完整流序号定位，排除 MP4 章节轨和位图字幕。MKV 使用独立的内核字幕读取器，保留播放游标。ASS/SSA 通过 `ass::Track::extract_with_raw` 一次提取结构化时间轴、CodecPrivate 和原始包，保留绘图和清屏事件。其他文本轨通过 `SubtitleScan` 提取。切轨、关闭字幕、换片或退出时，过期请求在下一次取消检查时停止，提交前再验证请求身份。
- 转录、搜索和 AI 独立请求文本时只提取文字，不读取完整字体或保留渲染包。外挂轨共用内核字符编码检测和标准 ASS/SSA 事件解析。包含绘图指令的脚本只提取可见文字。没有 [Events] 段的历史对话片段保留兼容解析。字体与像素留在本机原生进程中。
- 播放器按媒体位置减去字幕延迟取样。正延迟尚未到达时不显示，负延迟提前显示。使用左闭右开区间。MKV 优先采用包时长，缺失时取严格晚于当前时间的下一起点。没有可用终点的包不猜测时长。跨集回看保持既有身份校验与零偏移策略。
- 原生画面可用时按需启动一个字幕工作线程。它使用 subrs-core 解析、排版和 CPU 光栅化。提交端只保留最新请求和结果，复用静态区间，动画按媒体时间相差至少 16 ms 请求更新，相差超过 100 ms 的旧动画结果不可用。这是结果有效性规则，不能保证渲染帧率或端到端延迟。
- wgpu 在最终展示时按视频视口和黑边合成预乘透明度的局部纹理。暂停时也可单独刷新。视频历史与取证读回使用干净画面。只有当前会话、尺寸和时间范围的位图成功提交后才通知前端隐藏备用层。切轨、拖动、跳转、调整偏移、禁用或换片使旧结果失效。
- 加载中、无可用位图、无法提交或时间轴不一致时，先使用核心库给出的结构化样式，样式不完整则整帧回退到普通文本。旧编码交给核心库识别。没有文本的纯绘图在降级时可能消失。缺字时由字体库尝试替代字体，无法保证所有字体或复杂特效与其他渲染器逐像素一致。

## 资源与兼容性边界

额外保留的脚本数据最多 8 MiB 和 50,000 个包，原生解析最多 50,000 条事件、1,024 个样式和 64 条并发事件。光栅画布按视频宽高比适配 1920 × 1080。以上是单项预算，不代表进程内存上限。后台线程不能强制中断已进入的系统调用。

MKV 附件由内核通过 SeekHead、有限探测或全轨提取过程中遇到的附件目录定位。内嵌 ASS 复用提取后的读取器，能找到无索引的尾部附件。外挂脚本只做有限探测，找不到时使用其他可用字体。每个媒体最多缓存四条内嵌轨，只有保留了原始数据且发现字体的轨道才在缓存中保留读取器。

首次创建渲染器时，工作线程按目录逐个读取字体，识别 TrueType、OpenType 和字体集合。每次最多交付 16 个字体，单个上限 24 MiB，累计预算 48 MiB，已尝试的无效项也扣减字节预算。每 64 KiB 检查一次取消，切换会话或画布后丢弃旧任务。附件名仅作元数据，不写盘、不安装字体。脚本超出原始数据预算时保留完整的结构化时间轴，不渲染截断脚本。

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
cargo test --locked -p dawnsight-subtitle --test alhazen_subtitle_blackbox -- --ignored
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

在 Linux 上安装 Noto Sans CJK 后，从仓库根目录运行以下附加测试。容器只有一个 TTC 附件和一个普通文本附件。测试分别核对附件个数和 TTC 声明的字面数。禁用系统字体扫描的检查应能选中四个不同字面并找到对应字形。随后通过播放器加载混排字幕，比较内嵌轨与外挂脚本产生的位图。

```bash
set -eu
export DAWNSIGHT_CJK_DIR="$(mktemp -d)"
D=crates/dawnsight-player/tests/fixtures
TTC="${TTC:-/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc}"
sed -e 's/DejaVu Sans/Noto Sans CJK SC/' -e 's/First, line/杭州，字幕測試/' -e '/^Dialogue:/s/Second/東京駅・한국어/' \
  "$D/native.ass" >"$DAWNSIGHT_CJK_DIR/多言語.ass"
ffmpeg -hide_banner -v error -nostdin -n -i "$D/seek.webm" \
  -i "$DAWNSIGHT_CJK_DIR/多言語.ass" -i "$D/seek.srt" \
  -map 0:v -map 1:s -map 2:s -c copy \
  -attach "$TTC" -metadata:s:t:0 mimetype=font/collection -metadata:s:t:0 filename=movie.ttc \
  -attach Cargo.toml -metadata:s:t:1 mimetype=text/plain "$DAWNSIGHT_CJK_DIR/多言語.mkv"
cargo test --locked -p dawnsight-player --test native_ass -- --ignored
```

## 两小时双轨与累计字体预算

下列低码率夹具同时包含 7,200 条 ASS 和 7,200 条 SRT。使用上述 Noto Sans CJK Regular 集合（约 19 MiB）和 DejaVu Sans。第三份集合应因预算跳过，后续的小字体仍应可用。测试覆盖暂停时跨小时反向跳转、来回切轨、缓存复用和过期加载结果。它不衡量大码率文件的加载性能。

```bash
set -eu
export DAWNSIGHT_LONG_MKV="$(mktemp -d)/long.mkv"
dir="$(dirname "$DAWNSIGHT_LONG_MKV")"
TTC="${TTC:-/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc}"
FONT="${FONT:-/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf}"
sed '/^Dialogue:/,$d' crates/dawnsight-player/tests/fixtures/native.ass > "$dir/long.ass"
awk -v srt="$dir/long.srt" 'BEGIN {
  for (i=0; i<7200; i++) {
    t=sprintf("%02d:%02d:%02d",int(i/3600),int(i/60)%60,i%60)
    printf "Dialogue: 0,%s.00,%s.90,Default,,0,0,0,,ASS %d\n",t,t,i
    printf "%d\n%s,000 --> %s,900\nSRT %d\n\n",i+1,t,t,i > srt
  }
}' >> "$dir/long.ass"
ffmpeg -hide_banner -v error -nostdin -n -f lavfi -i color=s=64x48:r=2:d=7200 \
  -i "$dir/long.ass" -i "$dir/long.srt" -map 0:v -map 1:s -map 2:s \
  -c:v libvpx-vp9 -threads 2 -speed 8 -g 20 -c:s copy \
  -attach "$TTC" -attach "$TTC" -attach "$TTC" -attach "$FONT" \
  -metadata:s:t mimetype=font/collection -metadata:s:t:3 mimetype=font/ttf "$DAWNSIGHT_LONG_MKV"
cargo test --locked -p dawnsight-player --test long_subtitles -- --ignored
```

真机补测建议在 Windows、Linux 和 macOS 分别检查窗口缩放、全屏黑边、高 DPI、暂停切轨、正负延迟、变速、连续拖动与跨集回看。使用含中日文、繁体字、字体集合和卡拉 OK 的授权样本核对缺字与特效。自动化无窗口测试不覆盖系统窗口合成、真实声卡、不同显卡驱动或所有字体组合。
