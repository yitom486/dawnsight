// Codex App Server test peer behind the real ACP engine. Only synthetic cues.
import { writeFileSync } from "node:fs";
import { createInterface } from "node:readline";

const threadId = "f53b888e-5359-4273-94b5-a79dd290629a";
const send = (message) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
let sequence = 0;
let isolated = false;
let waiting;
const marker = name => writeFileSync(process.env.DAWNSIGHT_TEST_MARKERS + "/" + name, "ok");
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) continue;
  let result = {};
  if (method === "initialize") result = { serverInfo: { name: "replay-test", version: "1" } };
  if (method === "model/list") result = { data: [] };
  if (method === "account/read") result = { requiresOpenaiAuth: false };
  if (method === "thread/start" || method === "thread/resume") result = { thread: { id: threadId } };
  if (method === "thread/start") {
    isolated = params.cwd?.includes("dawnsight-question-") && !params.config?.mcp_servers
      && params.ephemeral === true && params.sandbox === "read-only";
  }
  if (method === "turn/interrupt" && waiting && params.turnId === waiting) {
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
    let delta = [
      "两句台词互相矛盾。",
      "```gen-ui",
      JSON.stringify({ meta: { title: "两段台词", root: "lines" } }),
      JSON.stringify({ id: "lines", type: "FrameStrip", props: { frames } }),
      "```",
    ].join("\n");
    if (input.includes("Dawnsight watched-dialogue.v2")) {
      const { cues, current, question } = JSON.parse(input.trim().split("\n").at(-1));
      const valid = isolated && sequence === 1 && question === "两集里谁开了门"
        && !/两句台词互相矛盾|我没到场|签收单|跳过的秘密|\.mp4|\.srt|sidecar:|startMs/.test(input)
        && current.join() === "1,2" && cues.every(c => c.season === 1 && !c.afterAnchor)
        && cues.map(c => c.episode + c.quote).join("") === "1门铃响了。1有人开门。2我也知道了。";
      delta = valid ? JSON.stringify({ refs: [cues[1].ref, cues[2].ref, cues[0].ref] }) : "非法上下文";
    }
    if (input.includes("Dawnsight watched-dialogue.v1")) {
      const { cues, question } = JSON.parse(input.trim().split("\n").at(-1));
      const valid = isolated && sequence === 1 && !/两句台词互相矛盾|我没到场|签收单|跳过的秘密|first.mp4/.test(input)
        && cues.map(c => c.quote).join("") === (question === "二刷提问" ? "门铃响了。有人开门。" : "门铃响了。");
      delta = valid ? JSON.stringify({ refs: cues.map(c => c.ref).reverse() }) : "非法上下文";
      if (question === "中断测试" && valid) {
        waiting = turnId;
        send({ id, result: { turn: { id: turnId } } });
        marker("waiting");
        continue;
      }
      if (question === "伪造卡片" && valid) delta = '{"refs":[],"caption":"不能显示的文本"}';
    }
    result = { turn: { id: turnId } };
    setTimeout(() => {
      send({ method: "item/agentMessage/delta", params: { threadId, turnId, delta } });
      send({ method: "turn/completed", params: { threadId, turn: { id: turnId, status: "completed" } } });
    }, 50);
  }
  send({ id, result });
}
