// Codex App Server test peer behind the real ACP engine. Only synthetic cues.
import { appendFileSync, existsSync, writeFileSync } from "node:fs";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";

const threadId = "f53b888e-5359-4273-94b5-a79dd290629a";
const send = (message) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
let sequence = 0;
let isolated = false;
let waiting;
let evidence;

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
    return JSON.parse(text).cues;
  }
  try {
    await rpc("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "offline", version: "1" } });
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n");
    const search = "dawnsight_search_watched", context = "dawnsight_watched_context";
    const { tools } = await rpc("tools/list", {});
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
      if (JSON.stringify(same) !== JSON.stringify([initial]) || JSON.stringify(all) !== JSON.stringify(same)) {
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
  if (method === "initialize") result = { serverInfo: { name: "replay-test", version: "1" } };
  if (method === "model/list") result = { data: [] };
  if (method === "account/read") result = { requiresOpenaiAuth: false };
  if (method === "thread/start" || method === "thread/resume") result = { thread: { id: threadId } };
  if (method === "thread/start") {
    evidence = params.config?.mcp_servers?.["dawnsight-watched"];
    isolated = params.cwd?.includes("dawnsight-question-") && evidence
      && Object.keys(params.config.mcp_servers).length === 1
      && evidence.args.join() === "--dawnsight-mcp" && evidence.env.DAWNSIGHT_MCP_TOOL_PROFILE === "watched"
      && Object.keys(evidence.env).length === 2 && !evidence.env.DAWNSIGHT_MCP_CONTEXT_FILE.startsWith(params.cwd)
      && existsSync(evidence.env.DAWNSIGHT_MCP_CONTEXT_FILE)
      && params.ephemeral === true && params.sandbox === "read-only";
  }
  if (method === "turn/interrupt" && waiting && params.turnId === waiting) {
    if (existsSync(evidence.env.DAWNSIGHT_MCP_CONTEXT_FILE)) throw Error("Evidence still available on cancel");
    marker("interrupted");
    send({ id, result });
    send({ method: "turn/completed", params: { threadId, turn: { id: waiting, status: "interrupted" } } });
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
    const watched = input.includes("Dawnsight watched-dialogue.v3")
      ? JSON.parse(input.trim().split("\n").at(-1)) : null;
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
        lookup = () => supplement(turnId, null, question);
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
      send({ method: "item/agentMessage/delta", params: { threadId, turnId, delta } });
      send({ method: "turn/completed", params: { threadId, turn: { id: turnId, status: "completed" } } });
    }, 50);
    if (lookup) continue;
  }
  send({ id, result });
}
