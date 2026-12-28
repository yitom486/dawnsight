# MCP 工具的真正并行执行

“MCP 支持并行”不是一个单点开关。一次工具调用能否真正重叠执行，要同时通过模型发射、Codex 调度、ACP 传输和 Dawnsight 服务端四层：

~~~text
模型是否一次提交多个调用
        ↓
Codex App Server 是否允许这些工具共享执行门
        ↓
ACP/codex-acp 是否只是转发事件而没有额外排队
        ↓
Dawnsight MCP 是否有空闲工作线程，队列是否允许本次读操作出队
~~~

只有最后能观察到多个工具的实际执行区间重叠，才叫真正并行。

## 1. 四层并行条件

| 层 | 控制点 | 失败时的表现 |
| --- | --- | --- |
| 模型发射层 | 模型一次产生多个调用，或 code mode 中使用 Promise.all | 调用本身就一个接一个产生 |
| Codex App Server | supports_parallel_tool_calls 或工具的 readOnlyHint | 多个调用进入后，在执行门排队 |
| ACP/codex-acp | stdio JSON-RPC 和事件转发 | 事件可能按顺序显示，但不应决定 MCP 执行锁 |
| Dawnsight MCP | 工作线程池、写入独占、重任务限流 | 服务端收到调用后仍然排队或互斥 |

## 2. Dawnsight 服务端本身支持并行

### 2.1 stdio 不是“一次只能执行一个请求”

MCP 使用 stdio 传输，但 JSON-RPC 是带 request id 的消息协议。客户端可以连续写入多条 tools/call，不必等待前一条响应。

[调度器](../../crates/dawnsight-mcp/src/executor.rs)在分配工作线程前判断请求能否执行。4 个线程中最多有 2 个同时执行重型读取。每类最多等待 64 个请求，超出后立即返回“当前请求过多，请稍后重试”。标准输入仍可接收取消通知。

| 请求 | 调度方式 |
| --- | --- |
| 播放上下文、字幕窗口等普通读取 | 可以越过等待名额的重型读取 |
| 截图、音视频片段、字幕搜索等重型读取 | 按到达顺序等候重任务名额，等待时不占线程 |
| 写入、批注提议、跳转和未知工具 | 等先前任务全部结束，独占执行，后来的读取也要等待 |

取消尚未出队的请求会立即释放队列位置和请求编号。正在执行的请求通过取消标记退出，服务端丢弃其响应。每个工具仍需通过 [ToolPolicy](../../crates/dawnsight-mcp/src/policy.rs) 授权。

### 2.2 本地聊天如何复用字幕和截图

- MCP 的字幕窗口、字幕搜索和章节证据共用当前选中的一条本地字幕轨。同轮并发首次读取只解析一次。宿主轮次递增且媒体、剧集和选轨一致时，下一轮可以复用已验证的解析结果。每次重新授权，按当前提问点、时长、窗口、关键词、页码和截止点计算结果。没有宿主轮次时只在原快照内复用。
- 外挂字幕每轮首次使用时重新核对目录候选和完整原文。内嵌字幕核对媒体文件版本及系统记录的文件变更时间，无法获取变更时间时重新提取并比较原文。切换来源、撤权、文件变更或读取失败时不采用旧内容。
- 有序字幕按起点和累计最大结束时间定位窗口，保留跨窗口的长台词。区间取证只看起点在区间内的候选，再排除跨越截止点的句子。乱序字幕的窗口保留原顺序。搜索首次使用时按播放顺序建索引，仅为转成 Unicode 小写后有变化的原句保留副本。
- 桌面主聊天和 MCP 进程各自最多保留一条轨道。每条的常驻数据预算为 8 MiB，含台词、时间索引、必要的原文和按需建立的搜索索引。预算不足时可放弃搜索索引、跨轮复用或整轨保留，查询仍然可用。临时读取、并发中的请求和响应体另计。
- 截图限本轮使用。同一媒体、时间点和渲染选项的并发截图共用已验证的帧。若两个批次部分重合，等待方会在首批完成后重新检查缓存，只提取缺失部分。首批失败或取消时，仍有效的请求可以重试。等待期间占一个重任务名额。场景检测的选点扫描独立进行。
- 读取宿主快照前先记录请求顺序。字幕和截图缓存都忽略迟到的旧快照，旧轮截图请求不能清掉新轮缓存。返回前复核本轮快照、媒体文件版本及使用的外挂字幕版本。各请求分别应用证据截止时间、图像字节预算和取消检查。在线字幕、章节任务和已看问答不复用主聊天的本地缓存。

本地聊天的普通截图最多保留一个[离线解码会话](../../crates/dawnsight-media/src/alhazen_video/sequence.rs)。没有其他截图正在解码时，第一批缺失的画面就可以启动会话，单张和多张都适用。Alhazen 解码器在同一线程内创建、使用和销毁，无需接入播放器。完整命中时不唤醒解码器，部分命中时只解码缺失的时间点。会话正忙时，互不重叠的请求仍可在另一个重任务名额内独立取帧。

每次请求在查找缓存和交付画面时都核对媒体文件版本及系统记录的变更时间。例如，原地改写后恢复原来的文件大小和修改时间，变更时间仍可使旧画面失效。文件系统不提供变更时间时，当前请求仍可截图，后续请求重新选点和解码。

下次缺失的第一个时间点必须晚于已取画面的实际呈现时间。回跳、远跳或落在同一呈现帧的请求重新打开文件。每批独立裁剪、编码并核算字节预算。解码结束、失败、取消或作用域失效后丢弃解码状态。

流声明尺寸和历次选中画面中最严格的限制决定跨请求复用范围。以下时间分别指视频内前进的距离和上次回复后的实际等待时间。

| 输入画面 | 最大前进距离 | 最长空闲时间 |
| --- | ---: | ---: |
| 不超过 1920 × 1088 个像素 | 3 秒 | 2 秒 |
| 超出上一档，至多 3840 × 2160 个像素 | 500 毫秒 | 750 毫秒 |
| 尺寸无效、任一边超过 4096 或总像素超限 | 不复用 | 不保留 |

较大画面在每个进程中最多保留一个空闲解码器。已有其他会话占用时直接释放当前解码器，正在执行的请求无需排队等待这个名额。其色彩转换工作区在等待前清零，最多保留约 31.6 MiB。解码器参考帧、显存和索引另计。即使没有新请求，空闲到期也会释放会话。这些限制不影响单批截图。

较大画面的批量截图还可在一次请求内[并行解码和处理图片](../../crates/dawnsight-media/src/alhazen_video/pipeline.rs)。打开时选中硬解且至少有两个不同的缺失时间点时，解码线程把一张已选画面的 CPU 数据交给工作线程做色彩转换、缩放和编码，同时开始解码下一张。工作线程每次只接收一张，不排队保存整批原始画面。解码器始终留在原线程。单张截图、直接选用软件解码或创建线程失败时按顺序处理。多个时间点共用同一画面时只编码一次，每份输出分别计入字节预算。取消和错误返回前均等待工作线程退出，不保留未完成的解码状态。

### 2.3 复测本地 stdio 延迟

在仓库根目录构建并运行。基准使用 Python 标准库、本地测试视频和临时字幕，走真实的工具发现、授权、解码和 JSON-RPC 响应路径，无需登录模型。若设置了 `CARGO_TARGET_DIR`，请使用该目录下的二进制路径。

~~~bash
cargo test --locked --workspace --features dawnsight-mcp/test-support --test chapter_blackbox_stdio
python3 scripts/bench-mcp-stdio.py target/debug/dawnsight-mcp-stdio-test-server --rounds 30
~~~

对照时固定构建配置、机器和样片，先另存旧版可执行文件。为上面的 Python 命令追加 `--baseline <旧版可执行文件路径>`，脚本会在混合负载和截图测试中逐轮交替两个版本的先后顺序，并比对两个版本返回的 JPEG 字节。输出记录发送请求至收到完整响应的中位数和 P95。混合负载分别在 0、2、4 个不同时间点的 H.264 截图请求后立即发出上下文查询。字幕测试在 2,000 条合成字幕上预热 5 次，再重复读取同一窗口。

截图测试先在一个进程中批量读取 100、400、800 毫秒三个画面，再重复该批次。另开一个进程依次发出三次单张请求，逐张核对 JPEG 字节。`3 calls / total` 包含首次启动解码器，`calls 2+3 / total` 仅统计后两次不同时间点的新画面，便于观察连续解码收益。各项计时均排除进程启动、工具发现和模型耗时。持续集成使用受控解码和请求顺序断言验证并发行为。

对照两版服务的连续批量截图耗时，可运行以下命令。

```bash
python3 scripts/bench-mcp-stdio.py target/debug/dawnsight-mcp-stdio-test-server --batch-only --baseline <旧版可执行文件路径> --rounds 30
```

每组在新进程中先取 0、100 毫秒的两张图。`forward` 组接着取 301、501 毫秒，`overlap` 组接着取 100、301 毫秒。脚本轮换新旧版本的运行顺序，分别报告首批、第二批和两批总耗时的 P50、P95。H.264 和 HEVC 的每张 JPEG 都要与独立进程中一次取完四个时间点的结果逐字节一致。

复测高分辨率连续截图时，准备一段 12 秒、有持续运动的本地测试视频。建议用相同编译配置的两个版本比较。

```bash
python3 scripts/bench-mcp-stdio.py target/release/dawnsight-mcp-stdio-test-server --series-clip sample-4k.mp4 --baseline <旧版可执行文件路径> --rounds 4
```

每组独立启动进程并先读取播放上下文。`100 ms` 默认从 2700 毫秒开始逐张前进到 3800 毫秒。若样片的关键帧间距为 10 秒，可追加 `--series-start-ms 8700`，观察远离上一个关键帧时的耗时。`sliding` 先取四张、原样重复一次，之后每次只替换一张。`four new` 每批取四张新画面。`jump` 混合 1.5 秒和 2.5 秒的跳转。分别统计首次、完全重复和后续请求，在不同批次、轮次和版本间逐字节核对相同时间点的 JPEG。记录测试机器、解码后端和关键帧间隔，这些都会影响结果。

要测连续追问，在相同构建配置下保存旧版服务，再执行以下两项对照。

~~~bash
python3 scripts/bench-mcp-stdio.py target/debug/dawnsight-mcp-stdio-test-server --followup-only --baseline <旧版可执行文件路径> --rounds 30
DAWNSIGHT_REPLAY_BENCH_ROUNDS=31 cargo test --locked --workspace --lib replay::tests::followup::long_track_follow_up_matches_fresh_selection -- --exact --nocapture
~~~

第一项用 7,200 句中英文外挂字幕模拟两小时时间轴，每轮启动新进程，连续发出三轮提问，逐项核对窗口、换词、翻页和收紧截止点后的 JSON。第二项在 20,000 句合成字幕上移动提问点，对比桌面每次重新读取和跨轮复用时准备回看引用的耗时，并核对两种路径选出的时间点。两项都不测视频解码或模型推理。

要核对内嵌字幕首次读取和多个工具同时取证，可使用同一对可执行文件运行以下命令。

~~~bash
python3 scripts/bench-mcp-stdio.py target/debug/dawnsight-mcp-stdio-test-server --embedded-only --baseline <旧版可执行文件路径> --rounds 30
python3 scripts/bench-mcp-stdio.py target/debug/dawnsight-mcp-stdio-test-server --joint-only --baseline <旧版可执行文件路径> --rounds 30
~~~

- `--embedded-only` 将相同的 7,200 句台词写进只有文本轨的 Matroska 容器，走原生解封装和字幕提取路径，验证三轮提问。这个样本不含交错的音视频包。
- `--joint-only` 先读取 12 秒双音轨 MKV 的内嵌中文字幕，再同时请求字幕窗口、两张截图、WAV 片段和静音及响度标记。另用 10 秒 48 kHz 双声道脉冲 WAV 同时请求两项音频工具。脚本核对字幕、时间点、静音和峰值，并逐字节比较音频和图片。组合耗时从同批请求写入到最后一个响应到达，各工具延迟不能相加。

两项音频工具独立读取音频。剪辑要求完整覆盖并按目标样本数重采样，标记可分析部分区间，分别从源采样率生成 16 kHz 和 48 kHz 数据。48 kHz 转 16 kHz 时，只有输入输出长度恰好为三比一才使用三样本平均。响度分析按 100 毫秒步长更新 400 毫秒窗口。返回主聊天前复核本地媒体版本和提问快照，过期结果会被丢弃。

### 2.4 跳转请求与取消

主聊天在有视频锚点的提问期间启动[桌面监听器](../../apps/desktop/src-tauri/src/acp/mcp_control.rs)，提问结束时通知线程退出并回收它。[跳转工具](../../crates/dawnsight-mcp/src/tools/seek.rs)先监听回执文件，再发布请求。双方都监听父目录，原子替换文件后按名称唤醒，并在订阅后立即复核，覆盖先写后订阅的情况。

同一工作区由文件锁串行保护跳转请求，冲突时返回忙碌提示。请求携带提问时间和轮次，宿主还会在播放器锁内检查完整媒体地址、当前加载实例、回看和取消状态。切换视频或重新打开同一地址都会使原请求失效。工具只接收本次 nonce 对应的回执，取消会唤醒等待线程并撤回请求。播放器已经执行的跳转不会回滚。

请求和回执的有效期均为 8 秒。漏报时工具每 200 毫秒复核回执，桌面端每秒复核一次请求，桌面目录监听不可用时按 400 毫秒复核。没有主聊天提问时，桌面端不扫描控制文件。

单独复测工具往返可运行下面的命令。脚本逐轮交替两个版本，用同一个每 1 毫秒检查请求的模拟宿主返回与请求位置相差 7 毫秒的回执，并检查 nonce、请求位置和返回位置。结果不含模型生成、桌面监听、实际解码或呈现时间。

~~~bash
python3 scripts/bench-mcp-stdio.py target/debug/dawnsight-mcp-stdio-test-server --seek-only --baseline <旧版可执行文件路径> --rounds 30
~~~

### 2.5 按需补查证据

主聊天优先复用本轮上下文和已有证据。只缺附近台词时直接查字幕窗口，检索结果已含前后句时避免重复展开。多个已知时间点用一次 `timestampsMs` 批量取帧。已看问答仅在本轮授权范围内补查，搜索按原顺序计算总数，只暂存请求页的最多 24 条命中。工具指引随可用工具和视频协商结果下发，授权仍由服务端独立校验。

主聊天在提问点之前的字幕窗口里筛选最多 32 条完整、可回看的台词，按原字幕顺序生成本轮引用。提示中只附时间和引用。桌面缓存还核对播放实例、配置和工作区。重新打开媒体或重置会话后，上一轮轨道无法复用。绑定回答和点击回看时仍重新读取证据，校验原句和引用。

在已看问答中，已知引用时可直接用 `dawnsight_watched_context`。按关键词找线索且需要上下文时，可向 `dawnsight_search_watched` 发送 `{"query":"灯塔","contextLines":2}`。每条命中按时间附带前后各至多两句，只能取同一集同一连续观看区间的授权台词。省略 `contextLines` 或传 0 保持原有返回结构。两种工具都在每次调用时重新读取可撤销的本轮授权。

### 2.6 离线测量首段正文与补查

从仓库根目录运行下面的命令。第二条使用 2.3 节构建的测试服务。

~~~bash
DAWNSIGHT_ACP_BENCH_ROUNDS=30 cargo test --locked --workspace --lib acp::latency_tests::chat_first_answer_offline -- --exact --nocapture
python3 scripts/bench-mcp-stdio.py target/debug/dawnsight-mcp-stdio-test-server --evidence-only --rounds 30
~~~

第一条在每轮使用新引擎，通过本地 Node 夹具立即返回固定文本，随后再复用同一会话提问。分别从进入 `AcpService::prompt` 计至首条正文事件和完成事件，输出微秒单位的 P50、P95 及总配置写入次数。这个口径不含视频证据准备、真实模型推理、网络和 WebView 绘制。连接、会话打开和提问结束时由工作线程关闭本次更新通道，消费完已排队事件即可结束。前端收到首块非空白正文后立即交付，后续相邻文本按帧合并。

第二条每轮在新进程中读取首个外挂字幕窗口，并在 2,000 条合成台词中对比「搜索后按引用补查」与「搜索时附带上下文」。脚本交替顺序，逐条核对五句台词、引用和提问点标记。两次调用只累加两段 stdio 耗时。可追加 `--baseline <旧版可执行文件路径>`，此时用旧版做两步查询、新版做合并查询，并对比两个版本的首次字幕读取。未指定旧版时，两种查询都走当前版本。

### 2.7 核对输入规模与取证次数

桌面新建主聊天时，ACP 在首次自由提问中加入[简短展示提示](../testing/chat-genui.md)。独立使用及恢复会话时 MCP 握手也带有这段提示。普通回答无需固定排版，助手需要卡片时可用只读工具 `dawnsight_get_display_guide` 按需查询说明。工具结果中的 JSON 文本去除缩进和排版换行，保留字段、字符串内部的空白、转义和图像。调用方应解析 JSON 后读取字段。媒体库冷查询从同一份元数据生成剧集和本集信息。

[已看问答离线对照](../ai-native-video-player.md#c4f-已看问答评测)使用相同题集，对两种补查方式逐题比较授权原句，再核对可回看片段。单独统计首轮提示的分词数、工具调用数和原句命中数。工具调用可以并行，一个模型回合也可以发起多次调用，因此不能从工具次数直接推算模型请求数或计费。

## 3. 真正卡住本次调用的 Codex 执行门

Codex App Server 在工具进入 handler 之前会判断工具是否支持并行。当前 Codex 0.153.4 的 MCP handler 逻辑等价于：

~~~rust
fn supports_parallel_tool_calls(&self) -> bool {
    self.tool_info.supports_parallel_tool_calls
        || self
            .tool_info
            .tool
            .annotations
            .as_ref()
            .and_then(|annotations| annotations.read_only_hint)
            .unwrap_or(false)
}
~~~

Codex 的并行执行门随后使用共享锁或独占锁：

~~~rust
let guard = if supports_parallel {
    lock.read().await
} else {
    lock.write().await
};

router.dispatch_tool_call(...).await;
~~~

因此：

- supports_parallel_tool_calls == true：多个工具可以同时进入 handler；
- readOnlyHint == true：即使服务器级 flag 没有设置，单个只读工具也可以共享执行门；
- 两者都没有：调用使用独占锁，后续调用排队。

官方实现还包含一个针对 read_only_hint 的单测，验证只读 annotations 可以在没有 server opt-in 的情况下允许并行：

<https://github.com/openai/codex/blob/rust-v0.153.4/codex-rs/core/src/tools/handlers/mcp.rs>

## 4. 为什么当前应优先使用 readOnlyHint

Dawnsight 最初可以在 MCP Server 配置中表达：

~~~json
{
  "supports_parallel_tool_calls": true
}
~~~

但当前 codex-acp 的 MCP 配置转换主要复制 command、args 和 env。它不会把这个 server-level 字段可靠地传入 Codex App Server：

<https://github.com/agentclientprotocol/codex-acp/blob/v1.7.0/src/CodexAcpClient.ts>

所以只在 dawnsight_mcp_server_entry 中添加 server flag 并不足够。

[服务端](../../crates/dawnsight-mcp/src/server.rs)根据工具的实际副作用生成 `annotations.readOnlyHint`。普通读取和重型读取都可声明只读。批注提议会改变待确认的工作区状态，和写字幕轨、保存剧情记忆一样需要独占执行。未知工具默认走独占路径，不能借提示字段绕过授权。

readOnlyHint 是 MCP 的提示字段，但在当前 Codex 版本中会直接参与并行调度，所以对 Dawnsight/Codex 组合具有实际执行效果。

## 5. 模型并行与执行并行是两回事

即使 Codex 执行门已经打开，模型也必须同时提交多个调用。

### 5.1 原生顶层调用

如果模型和请求路径支持原生 parallel tool calls，模型可以一次产生多个工具调用。此时 Codex 可以为它们分别启动执行任务。

### 5.2 Code mode 中的 Promise.all

某些模型路径可能关闭原生顶层 parallel_tool_calls，但允许模型生成代码，在代码中显式并行调用：

~~~javascript
const results = await Promise.all([
  dawnsight_get_transcript_window({ radiusSec: 5, offsetSec: 5 }),
  dawnsight_get_transcript_window({ radiusSec: 5, offsetSec: 10 }),
  dawnsight_get_transcript_window({ radiusSec: 5, offsetSec: 15 }),
]);
~~~

这解释了为什么“模型说使用了 Promise.all”与“日志中工具一个接一个开始”可以同时出现：

~~~text
模型层：可能已经同时提交
Codex 层：由于 readOnlyHint 缺失，进入独占执行门后排队
~~~

因此不能只看模型回复中的文字，也不能只看 ACP UI 的卡片顺序，必须看实际执行开始和结束时间。

## 6. ACP 的单读循环不等于工具只能串行

应用内 ACP 装配通常有一个 stdout reader 和一个 prompt 读取循环，这是为了保证 ACP 消息解析和 UI 事件顺序稳定：

~~~text
Agent stdout
    ↓
一个 read_one 循环
    ↓
session/update 事件转发
~~~

这个循环可能让 UI 按顺序显示事件，但它不应该决定 Codex App Server 内部多个 MCP handler 是否能够同时执行。执行是否重叠，应以 Codex 的并行执行门和 Dawnsight MCP 的 worker 时间区间为准。

同样，Dawnsight 的“一个 session 一次只处理一个 prompt”只限制会话轮次，不等于一轮内部的多个工具调用必须串行。

## 7. 日志应该怎样证明并行已经生效

在诊断日志中按进程与请求编号关联事件。`tools_call_received` 表示收到请求，`tool started` 的 `elapsed_ms` 记录提交至开始执行的等待时间，`tool finished` 的 `elapsed_ms` 记录工具本身的执行时间。微秒级请求可能显示为 0 ms。响应序列化和写回耗时由上面的 stdio 基准一并测量。

三次只读调用真正并行时，应该看到类似：

~~~text
10:00:00.000 call A received / started
10:00:00.001 call B received / started
10:00:00.002 call C received / started
10:00:02.100 call A completed
10:00:02.200 call B completed
10:00:02.300 call C completed
~~~

下面是依次执行的示例。

~~~text
10:00:00.000 call A started
10:00:02.100 call A completed
10:00:02.106 call B started
10:00:04.200 call B completed
10:00:04.206 call C started
~~~

如果多个请求早已到达却先后启动，结合队列耗时检查写入屏障和重任务名额。

## 8. 验收清单

### 工具注册

- tools/list 中的只读工具包含 annotations.readOnlyHint: true；
- 写工具没有被错误地标记为只读；
- annotations 没有被 Agent adapter 转换过程丢失；
- 当前 Codex 版本确实读取 read_only_hint。

### 执行时序

- 三个独立的普通读取在第一个完成前都出现实际 started；
- 总耗时接近最慢调用耗时，而不是三个耗时相加；
- Dawnsight worker 数量足以承接测试并发；
- 写工具仍然能够阻塞冲突的读写操作。

### 失败场景

- 工具未出现在 tools/list 时不能被手写调用；
- profile 或 capabilities 未开放时，tools/call 仍被拒绝；
- 取消会话时，所有并发中的调用都能收到取消信号并最终退出；
- Agent 连接断开时，worker 不会泄漏并继续写 stdout。

## 9. 结论

Dawnsight 的并行能力不是简单地把 MCP stdio 改成异步即可。完整方案是：

~~~text
tools/list 提供正确的 readOnlyHint
        ↓
Codex MCP handler 允许只读调用共享执行门
        ↓
Dawnsight TaskExecutor 使用多个 worker
        ↓
Dawnsight 读操作共享、写操作独占
        ↓
通过服务端 started/finished 日志验证实际重叠
~~~

对当前 codex-acp 路径而言，优先给真正只读工具增加 readOnlyHint: true，比只添加 server-level supports_parallel_tool_calls 更可靠。

