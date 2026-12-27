// Codex App Server test peer behind the real ACP engine. Only synthetic cues.
import { appendFileSync, existsSync, writeFileSync } from "node:fs";
import { spawn, spawnSync } from "node:child_process";
import { createInterface } from "node:readline";
import { isDeepStrictEqual } from "node:util";
import { decodeWatchedPrompt } from "./watched-prompt.mjs";

const threadId = "f53b888e-5359-4273-94b5-a79dd290629a";
const send = (message) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
let sequence = 0;
let isolated = false;
let waiting;
let evidence;

// Check each referenced region against the delivered JPEG, independently
// of the presentation timestamps. Only the synthetic comparison fixture
// has this marker and the alternating dark/light backgrounds.
function verifyComparisons(input, images) {
  const home = process.env.DAWNSIGHT_TEST_MARKERS;
  if (!existsSync(home + "/comparison-mode")) return;
  const right = images.map(url => {
    const { status, stdout } = spawnSync("ffmpeg", [
      "-loglevel", "error", "-i", "pipe:0", "-vf", "scale=64:36:flags=area,format=gray",
      "-threads:v", "1", "-f", "rawvideo", "-",
    ], { input: Buffer.from(url.split(",")[1], "base64") });
    if (status || stdout.length !== 64 * 36) throw Error("Cannot check JPEG");
    return stdout[64 * 16] > 110;
  });
  const recall = input.includes("本集已看画面对照");
  if (recall ? right.join() !== "false,false,true,true" || !input.includes("两段时间不连续")
    : new Set(right).size !== 2 || !input.includes("大范围画面变化")) {
    throw Error("Missing a view in the comparison fixture");
  }
  const pairs = [...input.matchAll(/第([1-4])张（(\d+)%,(\d+)%）与第([1-4])张（(\d+)%,(\d+)%）/g)];
  const inJacket = (i, x, y) => right[i-1]
    ? x >= 56 && x <= 91 && y >= 38 && y <= 95
    : x >= 4 && x <= 40 && y >= 22 && y <= 78;
  for (const pair of pairs) {
    const [i, x, y, j, u, v] = pair.slice(1).map(Number);
    if (i >= j || right[i-1] === right[j-1] || !inJacket(i,x,y) || !inJacket(j,u,v)
        || !input.includes(recall ? "不单凭相似认定身份" : "不能单凭相似认定身份或连续动作")) {
      throw Error("Invalid comparison in visual question");
    }
  }
  writeFileSync(home + "/comparison-count", String(pairs.length));
}

// Only agent decisions are synthetic. Run the desktop's actual MCP process.
async function supplement(turnId, initial, evaluation) {
  const child = spawn(evidence.command, evidence.args, {
    env: { ...process.env, ...evidence.env }, stdio: ["pipe", "pipe", "inherit"],
  });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  let serial = 0;
  async function rpc(method, params) {
    const id = ++serial;
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
    const reply = JSON.parse((await lines.next()).value);
    if (reply.id !== id || reply.error) throw Error("MCP protocol failure");
    return reply.result;
  }
  async function call(tool, args) {
    const item = { id: "read-" + serial, type: "mcpToolCall", server: "dawnsight-watched", tool, arguments: args };
    send({ method: "item/started", params: { threadId, turnId, item } });
    const result = await rpc("tools/call", { name: tool, arguments: args });
    send({ method: "item/completed", params: { threadId, turnId, item: { ...item, status: "completed", result } } });
    const text = result.content[0].text;
    if (result.isError || /跳过的秘密|startMs|sidecar:|\.mp4|\.srt|PrivateIntro|PrivateEnding/.test(text)) throw Error("Unsafe MCP result");
    if (tool === "dawnsight_watched_frame") {
      const image = result.content[1];
      if (JSON.parse(text).ref !== args.ref || image?.type !== "image" || image.mimeType !== "image/jpeg") {
        throw Error("Missing scoped JPEG");
      }
      const { status, stdout } = spawnSync("ffmpeg", [
        "-loglevel", "error", "-i", "pipe:0", "-vf", "scale=1:1,format=rgb24",
        "-threads:v", "1", "-f", "rawvideo", "-",
      ], { input: Buffer.from(image.data, "base64") });
      if (status || stdout.length !== 3) throw Error("Invalid scoped JPEG");
      return stdout;
    }
    return JSON.parse(text).cues;
  }
  try {
    await rpc("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "offline", version: "1" } });
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n");
    const search = "dawnsight_search_watched", context = "dawnsight_watched_context";
    const { tools } = await rpc("tools/list", {});
    if (evaluation === "对照背包和行李的画面") {
      const frame = "dawnsight_watched_frame";
      if (tools.map(t => t.name).join() !== [search, context, frame].join()) throw Error("Unexpected scope");
      const [a] = await call(search, { episode: 1, query: "背包" });
      const [b] = await call(search, { episode: 2, query: "行李" });
      const red = await call(frame, { ref: a.ref, position: "early" });
      const blue = await call(frame, { ref: b.ref, position: "late" });
      if (red[0] < 220 || red[2] > 20 || blue[2] < 220 || blue[0] > 20) throw Error("Wrong episode");
      marker("read-both-frames");
      return JSON.stringify({ interpretation: [{ text: "两张图依次为红色、蓝色。", refs: [a.ref, b.ref] }] });
    }
    if (tools.map(t => t.name).join() !== [search, context].join()) throw Error("Unexpected tools");
    if (evaluation === "阿禾最后把包裹寄到了哪里？") {
      const both = await call(search, { query: "周禾" });
      if (both.map(c => c.episode).join() !== "1,2") throw Error("Missing alias or destination");
      return JSON.stringify({ interpretation: [{ text: "阿禾是周禾，寄往青屿。", refs: both.map(c => c.ref) }] });
    }
    if (evaluation === "她在灯塔发现了什么？") {
      const [anchor] = await call(search, { query: "灯塔" });
      const nearby = await call(context, { ref: anchor.ref, radius: 3 });
      return JSON.stringify({ refs: [anchor.ref, nearby.find(c => c.quote.includes("铜钥匙")).ref] });
    }
    if (evaluation === "有没有说过保险箱的密码？") {
      if ((await call(search, { query: "密码" })).length) throw Error("Replay-only line available");
      return JSON.stringify({ refs: [] });
    }
    if (initial) {
      const same = await call(context, { ref: initial.ref, radius: 6 });
      const all = await call(search, {});
      if (!isDeepStrictEqual(same, [initial]) || !isDeepStrictEqual(all, same)) {
        throw Error("Unexpected chapter lookup");
      }
      return JSON.stringify({ refs: [same[0].ref] });
    }
    if ((await call(search, { query: "暗号" })).length) throw Error("Unexpected literal hit");
    const found = await call(search, { query: "小林", episode: 1 });
    if (found.length !== 1 || found[0].quote !== "小林藏起了车票。") throw Error("Search escaped scope");
    const nearby = await call(context, { ref: found[0].ref });
    if (nearby.map(c => c.quote).join("") !== "你在找什么？小林藏起了车票。就在抽屉里。") throw Error("Wrong context");
    return JSON.stringify({ interpretation: [
      { text: "根据相邻回答，车票可能藏在抽屉里。", refs: [nearby[2].ref, found[0].ref] },
    ] });
  } finally {
    child.stdin.end();
  }
}
const marker = name => writeFileSync(process.env.DAWNSIGHT_TEST_MARKERS + "/" + name, "ok");
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) continue;
  let result = {};
  if (method === "initialize" || method === "turn/start") {
    appendFileSync(process.env.DAWNSIGHT_TEST_MARKERS + "/agent-calls", "1");
  }
  if (method === "initialize") result = { userAgent: "replay-test/1.0.0", serverInfo: { name: "replay-test", version: "1" } };
  if (method === "thread/list") result = { data: [], nextCursor: null };
  if (method === "model/list") {
    // The native client checks the selected model's advertised modalities
    // before forwarding frames. Keep the visual peer separate from imports.
    const batch = ["backfill", "research"].some(f => existsSync(process.env.DAWNSIGHT_TEST_MARKERS + "/" + f));
    const models = batch ? ["large", "small"] : ["replay-model"];
    result = { data: models.map((model, index) => ({
      id: model, model, displayName: model, description: model, isDefault: index === 0,
      hidden: false, supportedReasoningEfforts: [{reasoningEffort: "low", description: "low"}],
      defaultReasoningEffort: "low", inputModalities: batch ? ["text"] : ["text", "image"], supportsPersonality: false,
    })) };
  }
  if (method === "account/read") result = { requiresOpenaiAuth: false };
  if (method === "thread/unsubscribe") result = { status: "unsubscribed" };
  if (method === "thread/start" || method === "thread/resume") result = {
    thread: { id: threadId, cwd: params.cwd },
    model: params.model || "replay-model",
    sandbox: { type: params.sandbox === "workspace-write" ? "workspaceWrite" : "readOnly" },
    approvalPolicy: params.approvalPolicy,
  };
  if (method === "thread/start") {
    sequence = 0;
    evidence = params.config?.mcp_servers?.["dawnsight-watched"];
    const envKeys = evidence ? Object.keys(evidence.env) : [];
    const allowedEnv = new Set([
      "DAWNSIGHT_MCP_CONTEXT_FILE",
      "DAWNSIGHT_MCP_TOOL_PROFILE",
      "LD_LIBRARY_PATH",
      "DYLD_LIBRARY_PATH",
    ]);
    isolated = params.cwd?.includes("dawnsight-question-") && evidence
      && Object.keys(params.config.mcp_servers).length === 1
      && evidence.args.join() === "--dawnsight-mcp" && ["watched", "watched-visual"].includes(evidence.env.DAWNSIGHT_MCP_TOOL_PROFILE)
      && envKeys.every(k => allowedEnv.has(k)) && Boolean(evidence.env.DAWNSIGHT_MCP_CONTEXT_FILE)
      && !evidence.env.DAWNSIGHT_MCP_CONTEXT_FILE.startsWith(params.cwd)
      && existsSync(evidence.env.DAWNSIGHT_MCP_CONTEXT_FILE)
      && params.ephemeral === true && params.sandbox === "read-only";
  }
  if (method === "turn/interrupt" && waiting && params.turnId === waiting) {
    if (evidence && existsSync(evidence.env.DAWNSIGHT_MCP_CONTEXT_FILE)) throw Error("Evidence still available on cancel");
    // A real provider may take time to acknowledge the interrupt. The host
    // must keep the private transport alive while access is already revoked.
    if (evidence) await new Promise(resolve => setTimeout(resolve, 100));
    send({ id, result });
    send({ method: "turn/completed", params: { threadId, turn: { id: waiting, status: "interrupted" } } });
    marker("interrupted");
    continue;
  }
  if (method === "turn/start") {
    const turnId = "fixture-" + ++sequence;
    const input = params.input.map((block) => block.text ?? "").join("\n");
    const references = new Map([...input.matchAll(/(\d+)=(\d+-\d+:\d+)/g)].map((m) => [+m[1], m[2]]));
    const frames = [[8000, "签收单在这里。"], [3000, "我没到场。"]].map(([startMs, quote]) => ({
      startMs, quote, caption: quote, sourceRef: references.get(startMs),
    }));
    let lookup;
    let delta = [
      "两句台词互相矛盾。",
      "```gen-ui",
      JSON.stringify({ meta: { title: "两段台词", root: "lines" } }),
      JSON.stringify({ id: "lines", type: "FrameStrip", props: { frames } }),
      "```",
    ].join("\n");
    if (input.includes("Dawnsight companion.v1")) {
      const { lines, question } = JSON.parse(input.trim().split("\n").at(-1));
      const casual = question === "谁和周禾是一家人？";
      if (evidence || !input.includes(casual ? "轻松聊剧" : "语言学习") || input.includes("first.mp4") ||
          input.includes("留意妹妹这个称呼") ||
          (!casual && question !== undefined && question !== "这里的妹妹指谁？") ||
          JSON.stringify(lines) !== JSON.stringify([[1, "小夏是周禾的妹妹。"]]) ||
          params.input.some(b => b.type !== "text")) throw Error("Unscoped companion");
      const text = casual ? "小夏呀，她是周禾的妹妹。" : question ? "妹妹指的是小夏" : "留意妹妹这个称呼";
      delta = JSON.stringify({ line: 1, text });
    }
    if (input.includes("Dawnsight report-sequence.v1")) {
      const {startMs,endMs,framesMs} = JSON.parse(input.trim().split("\n").at(-2));
      if(evidence || !input.includes("未附原声") || input.includes("first.mp4") || endMs-startMs>4000 ||
        framesMs.length<2 || framesMs.length>3 || params.input.filter(b=>b.type==="image").length!==framesMs.length ||
        framesMs.some((ms,i)=>ms<startMs || ms>=endMs || (i && ms<=framesMs[i-1]))) throw Error("Bad timed review");
      delta=JSON.stringify({answer:"已经对照前后画面"});
    }
    if (input.includes("Dawnsight report-review.v1")) {
      const images=params.input.filter(b=>b.type==="image");
      const data=JSON.parse(input.trim().split("\n").at(-1));
      if (evidence || images.length!==1 || !images[0].url.startsWith("data:image/jpeg;base64,/9j/") ||
          !input.includes("dBFS") || input.includes("first.mp4") || data.question!=="看清局部了吗" || !data.selected.observation) throw Error("Bad review");
      delta=JSON.stringify(input.includes("不可再申请图片") ? {answer:"已检查局部图和音量"} : {crop:[200,200,500,500]});
    }
    if (input.includes("Dawnsight report-question.v1")) {
      const {question, selected, summary, recent} = JSON.parse(input.trim().split("\n").at(-1));
      if (evidence || question !== "证据够吗" || selected.idea !== "门铃之后有人开门" ||
          summary !== "合并字幕与抽样" || recent.length || input.includes("first.mp4") ||
          input.includes("样本编号") || params.input.some(b => b.type === "image"))
        throw Error("Bad report question scope");
      delta = JSON.stringify({answer:"需要核对来访者身份"});
    }
    if (input.includes("Dawnsight report-reference.v1")) {
      const {idea, intro} = JSON.parse(input.trim().split("\n").at(-1));
      if (evidence || idea !== "门铃之后有人开门" || !intro || input.includes("有人开门。") ||
          input.includes("first.mp4") || params.input.some(b => b.type === "image")) throw Error("Bad reference scope");
      delta = JSON.stringify({quote: Array.from(intro).slice(0,40).join(""), explanation:"门铃用于提示来访。"});
    }
    const cut = existsSync(process.env.DAWNSIGHT_TEST_MARKERS + "/brief-cut");
    if (input.includes("Dawnsight report-stills.v2")) {
      const {windows, options} = JSON.parse(input.trim().split("\n").at(-1));
      const images = params.input.filter(block => block.type === "image").map(block => block.url);
      if (evidence || images.length < 1 || images.length > 4 || windows.length !== images.length ||
          input.includes("first.mp4") || !images.every(url => url.startsWith("data:image/jpeg;base64,/9j/")) ||
          windows.some(w => w.startMs < 0 || w.startMs >= w.endMs || w.endMs > 40000) ||
          existsSync(process.env.DAWNSIGHT_TEST_MARKERS + "/already-analyzed")) throw Error("Invalid still evidence");
      if (cut) {
        const colors = images.map(url => {
          const {status,stdout} = spawnSync("ffmpeg", ["-loglevel","error","-i","pipe:0","-vf",
            "scale=2:2:flags=area,format=rgb24","-threads:v","1","-f","rawvideo","-"],
            {input:Buffer.from(url.split(",")[1],"base64")});
          if (status || stdout.length !== 12) throw Error("Missing JPEG");
          return stdout[0]>200 ? "red" : stdout[2]>200 ? "blue" : "other";
        });
        // The brief state wins the early slot. Repeated red is represented
        // by a late frame. Check decoded pixels against both host timestamps.
        if (colors.join() !== "blue,red" || windows[0].startMs < 3400 || windows[0].startMs >= 3700 ||
            windows[1].startMs < 30000 ||
            options.length) throw Error("Missed short cut or failed to deduplicate static frames");
      }
      delta = JSON.stringify({samples: images.map((_,i) => ({id:i+1,observation:"样本编号" + (i+1)})),inspect:options.map((_,i)=>i+1)});
    }
    if (input.includes("Dawnsight transcript-synthesis.v1")) {
      const {stills, parts} = JSON.parse(input.trim().split("\n").at(-1));
      if (evidence || (parts.length && !input.includes("核对最后一句")) || input.includes("考虑其他可能的解释") ||
          params.input.some(b=>b.type==="image") || stills.some((w,i)=>i && stills[i-1].endMs>w.startMs))
        throw Error("Bad synthesis scope");
      if (cut) {
        if (stills.length !== 2 || parts.length || !stills[0].change) throw Error("Missing cut");
      } else if (!input.includes("样本编号4") || stills.length <= 4 || stills.length > 12 ||
                 !stills.some(s=>s.followUp) || stills.at(-1).startMs < 30000) throw Error("Bad sampling coverage");
      marker("already-analyzed");
      delta = JSON.stringify({title:"门口的线索",summary:parts.length?"合并字幕与抽样":"仅分析静帧"});
    }
    if (input.includes("Dawnsight transcript-research.v1")) {
      const {lines} = JSON.parse(input.trim().split("\n").at(-1));
      if (evidence || lines.length !== 5 || lines[4][1] !== "有人开门。" || input.includes("first.mp4")) {
        throw Error("Incomplete or unisolated transcript task");
      }
      delta = JSON.stringify({ title: "门口的线索", summary: "核对最后一句", points: [
        {idea: "门铃之后有人开门", lines: [3, 5], expansion: "考虑其他可能的解释"},
      ] });
    }
    if (input.includes("Dawnsight story-backfill.v2") && input.includes("已看片段，可能不连续")) {
      const {episode, lines} = JSON.parse(input.trim().split("\n").at(-1));
      if (evidence || params.model !== "small" || episode !== 1 ||
          JSON.stringify(lines) !== JSON.stringify([[1,"小夏是周禾的妹妹。"]]) ||
          input.includes("first.mp4") || existsSync(process.env.DAWNSIGHT_TEST_MARKERS + "/auto-answered"))
        throw Error("Unexpected or repeated automatic analysis");
      marker("auto-answered");
      delta = JSON.stringify({memories:[{kind:"relation",subject:"小夏",object:"周禾",predicate:"妹妹",
        title:"兄妹关系",summary:"小夏是周禾的妹妹。",lines:[1]}]});
    } else if (input.includes("Dawnsight story-repair.v1")) {
      if (sequence >= 4 && sequence <= 5 && input.includes("第1条") && !input.includes("证词")) {
        if (sequence === 5) marker("retry-second-batch");
        delta = JSON.stringify({ memories: [{kind:"event",title:"无效",summary:"待纠正",lines:[0]}] });
      } else if (sequence !== 2 || params.model !== "small" || !input.includes("第2条") || input.includes("证词")) {
        throw Error("Expected incremental same-session repair without transcript");
      } else {
        delta = JSON.stringify({ memories: [{kind:"event",title:"审核排除项",summary:"不应入库",lines:[2]}] });
      }
    } else if (input.includes("Dawnsight story-backfill.v3")) {
      const {episode, block, lines} = JSON.parse(input.trim().split("\n").at(-1));
      const resumed = existsSync(process.env.DAWNSIGHT_TEST_MARKERS + "/retry-second-batch");
      if (resumed && episode === 1 && block === 1) throw Error("Resent verified batch");
      if (sequence !== (block === 2 && !resumed ? 3 : 1) || !input.includes("使用简体中文")) {
        throw Error("Unexpected episode session or language");
      }
      const expected = n => episode === 2 ? ["민수가 왔다.", "지수도 왔다."][n - 1]
        : n === 2 && [3, 4].includes(episode)
        ? (episode === 3 ? "周禾" : "阿禾") + "收好车票。"
        : episode === 5 && n === 2 ? "第5集证词2。陈真与林雪是同事。" : `第${episode}集证词${(block-1)*240+n}。`;
      if (evidence || params.model !== "small" || episode < 1 || episode > 6 ||
          lines.length !== (episode === 1 && block === 1 ? 240 : 2) ||
          lines.some(([n, text]) => text !== expected(n))) throw Error("Invalid subtitle import");
      if (episode === 2 && !existsSync(process.env.DAWNSIGHT_TEST_MARKERS + "/waiting")) {
        waiting = turnId;
        send({ id, result: { turn: { id: turnId } } });
        marker("waiting");
        continue;
      }
      if (episode === 1 && existsSync(process.env.DAWNSIGHT_TEST_MARKERS + "/waiting")) {
        throw Error("Resent a committed episode");
      }
      delta = JSON.stringify({ memories: [{ ...(episode === 5 ? {kind:"relation",subject:"陈真",object:"林雪",predicate:"同事"} : {kind:"event"}), title: `第${episode}集线索${block}`,
        summary: "合成证词", lines: block === 2 && !resumed ? [0] : [1, lines.length] },
        ...(episode === 1 && block === 1 ? [{kind:"event",title:"无效",summary:"待纠正",lines:[0]}] : [])] });
    }
    const recall = input.includes("本集已看画面对照");
    if (recall || input.includes("附图按时间顺序取自本集")) {
      if (!input.includes("dawnsight_get_display_guide") || input.includes("```gen-ui") ||
          input.includes("回答先用一句话")) {
        throw Error("Expected the optional display hint without a card template");
      }
      const images = params.input.filter(block => block.type === "image").map(block => block.url);
      const intervals = [...input.matchAll(/(?:取自本集|较早片段|刚才片段) (\d+)–(\d+) 毫秒/g)]
        .map(m => m.slice(1).map(Number));
      const times = input.match(/取样位置约为 ([0-9、]+) 毫秒/)?.[1].split("、").map(Number);
      if (intervals.length !== (recall ? 2 : 1) || times?.length !== 4 ||
          (recall && intervals[0][1] + 4000 > intervals[1][0]) ||
          !times.every((ms, i) => {
            const [a, b] = intervals[recall && i >= 2 ? 1 : 0];
            return ms >= a && ms < b && (!i || times[i-1] < ms);
          }) ||
          /first\.mp4|sidecar:|本集简介|本轮台词引用/.test(input) || images.length !== 4 || new Set(images).size !== 4 || sequence !== 1 ||
          !images.every(url => url.startsWith("data:image/jpeg;base64,/9j/") &&
            Buffer.from(url.split(",")[1], "base64").subarray(-2).toString("hex") === "ffd9")) {
        throw Error("Expected four distinct JPEGs on the first submitted prompt");
      }
      verifyComparisons(input, images);
      writeFileSync(process.env.DAWNSIGHT_TEST_MARKERS + "/four-jpegs",
        JSON.stringify(intervals));
      delta = "收到四张有序画面。";
    }
    const profile = evidence?.env.DAWNSIGHT_MCP_TOOL_PROFILE;
    const prompt = decodeWatchedPrompt(input, profile);
    if (profile === "watched-visual" && isolated && sequence === 1 &&
        prompt.current?.join() === "1,2" &&
        !/跳过的秘密|startMs|sidecar:|\.mp4|\.srt|PrivateIntro|PrivateEnding/.test(input)) {
      lookup = () => supplement(turnId, null, prompt.question);
    }
    const watched = profile === "watched" ? prompt : null;
    if (watched?.current) {
      const { cues, current, question } = watched;
      const valid = isolated && sequence === 1
        && !/两句台词互相矛盾|我没到场|签收单|跳过的秘密|PrivateIntro|PrivateEnding|\.mp4|\.srt|sidecar:|startMs/.test(input)
        && current.join() === "1,2" && cues.every(c => c.season === 1 && !c.afterAnchor);
      const ordinary = question === "两集里谁开了门"
        && cues.map(c => c.episode + c.quote).join("") === "1门铃响了。1有人开门。2我也知道了。";
      const long = question === "小林把车票放在哪里" && cues.length === 96
        && cues.slice(0, 3).map(c => c.episode + c.quote).join("") === "1你在找什么？1小林藏起了车票。1就在抽屉里。"
        && cues.slice(3, -1).every(c => c.episode === 1 && c.quote.startsWith("背景台词"))
        && cues.at(-1).episode === 2 && cues.at(-1).quote === "我也知道了。";
      const clean = cues.length === 96 && !/小何|early|fixture|corrected|claimId|entityId|knownBy/.test(input)
        && cues.every(c => Object.keys(c).sort().join() === "afterAnchor,episode,quote,ref,season")
        && cues.at(-1).episode === 2 && cues.at(-1).quote === "我也知道了。";
      const witness = clean && question === "小林得知此事了吗"
        && cues[1].quote === "门铃响了。" && cues[1].episode === 1;
      const corrected = clean && question === "小林得知此事了吗？"
        && cues.slice(0, -1).every(c => c.episode === 1 && c.quote.startsWith("背景台词"));
      const chapter = question === "两集开头说了什么"
        && cues.map(c => c.episode + c.quote).join("") === "1门铃响了。2我也知道了。";
      const phrase = clean && question === "谁提到「Blue Station」"
        && cues[1].episode === 1 && cues[1].quote === "Blue Station 开放。"
        && cues.slice(3, -1).every(c => c.quote.startsWith("Station Blue "));
      const refs = corrected ? [] : chapter ? cues.map(c => c.ref)
        : ordinary ? [cues[1].ref, cues[2].ref, cues[0].ref] : [cues[1]?.ref];
      delta = valid && (ordinary || long || witness || corrected || chapter || phrase)
        ? JSON.stringify({ refs })
        : "非法上下文";
      if (valid && ordinary) {
        delta = JSON.stringify({ interpretation: [
          { text: "只能确认有人开门，第二集的说法没有指明是谁。", refs: [refs[0], refs[1]] },
          { text: "门铃与开门可能有关，不能据此确认来人身份。", refs: [refs[2], refs[0]] },
        ] });
      }
      if (valid && process.env.DAWNSIGHT_EVAL_PEER === "1" && cues.length === 96) {
        // Keep the forced search + context path as a control. In the second
        // run, only answer directly when both original lines were delivered.
        const anchor = cues.find(c => c.quote.includes("灯塔"));
        const answer = cues.find(c => c.episode === anchor?.episode && c.quote.includes("铜钥匙"));
        if (process.env.DAWNSIGHT_EVAL_INITIAL === "1" && question === "她在灯塔发现了什么？"
            && anchor && answer) {
          delta = JSON.stringify({ refs: [anchor.ref, answer.ref] });
        } else {
          lookup = () => supplement(turnId, null, question);
        }
      }
      if (valid && clean && question === "请查暗号" && !/车票|抽屉/.test(input)) {
        lookup = () => supplement(turnId);
      }
    }
    if (watched && !watched.current) {
      const { cues, question } = watched;
      const valid = isolated && sequence === 1 && !/两句台词互相矛盾|我没到场|签收单|跳过的秘密|PrivateIntro|PrivateEnding|第1章|first.mp4/.test(input)
        && cues.map(c => c.quote).join("") === (question === "二刷提问" ? "门铃响了。有人开门。" : "门铃响了。");
      delta = valid ? JSON.stringify({ refs: cues.map(c => c.ref).reverse() }) : "非法上下文";
      if (question === "小林得知此事了吗" && valid) {
        delta = JSON.stringify({ interpretation: [{ text: "门铃响过，无法确认小林是否知情。", refs: [cues[0].ref] }] });
      }
      if (question === "本章台词" && valid) lookup = () => supplement(turnId, cues[0]);
      if (question === "中断测试" && valid) {
        waiting = turnId;
        send({ id, result: { turn: { id: turnId } } });
        marker("waiting");
        continue;
      }
      if (question === "伪造卡片" && valid) {
        delta = JSON.stringify({ interpretation: [
          { text: "不能显示的文本", refs: [cues[0].ref] },
          { text: "伪造引用", refs: ["another-turn"] },
        ] });
      }
    }
    result = { turn: { id: turnId } };
    if (lookup) {
      send({ id, result });
      delta = await lookup();
    }
    setTimeout(() => {
      const notify = (method, data) => send({ method, params: { threadId, turnId, ...data } });
      const item = { id: "answer-" + turnId, type: "agentMessage" };
      notify("item/agentMessage/delta", { itemId: "discard-" + turnId, delta: "废弃的草稿" });
      notify("error", { willRetry: true, message: "fixture_retry_details" });
      notify("item/started", { item });
      notify("item/agentMessage/delta", { itemId: item.id, delta });
      const usage = {
        inputTokens: 80, cachedInputTokens: 32, outputTokens: 21, reasoningOutputTokens: 7, totalTokens: 101,
      };
      notify("thread/tokenUsage/updated", { tokenUsage: { last: usage, total: usage } });
      notify("item/completed", { item: { ...item, text: delta } });
      send({ method: "turn/completed", params: { threadId, turn: { id: turnId, status: "completed" } } });
    }, 50);
    if (lookup) continue;
  }
  send({ id, result });
}
