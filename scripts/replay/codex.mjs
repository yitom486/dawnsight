// Codex App Server test peer behind the real ACP engine. Only synthetic cues.
import { appendFileSync, writeFileSync } from "node:fs";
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
  if (method === "initialize" || method === "turn/start") {
    appendFileSync(process.env.DAWNSIGHT_TEST_MARKERS + "/agent-calls", "1");
  }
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
    }
    if (input.includes("Dawnsight watched-dialogue.v1")) {
      const { cues, question } = JSON.parse(input.trim().split("\n").at(-1));
      const valid = isolated && sequence === 1 && !/两句台词互相矛盾|我没到场|签收单|跳过的秘密|PrivateIntro|PrivateEnding|第1章|first.mp4/.test(input)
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
