// Codex App Server test peer behind the real ACP engine. Only synthetic cues.
import { createInterface } from "node:readline";

const threadId = "f53b888e-5359-4273-94b5-a79dd290629a";
const send = (message) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
let sequence = 0;
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) continue;
  let result = {};
  if (method === "initialize") result = { serverInfo: { name: "replay-test", version: "1" } };
  if (method === "model/list") result = { data: [] };
  if (method === "account/read") result = { requiresOpenaiAuth: false };
  if (method === "thread/start" || method === "thread/resume") result = { thread: { id: threadId } };
  if (method === "turn/start") {
    const turnId = "fixture-" + ++sequence;
    const input = params.input.map((block) => block.text ?? "").join("\n");
    const references = new Map([...input.matchAll(/(\d+)=(\d+-\d+:\d+)/g)].map((m) => [+m[1], m[2]]));
    const frames = [[8000, "签收单在这里。"], [3000, "我没到场。"]].map(([startMs, quote]) => ({
      startMs, quote, caption: quote, sourceRef: references.get(startMs),
    }));
    const delta = [
      "两句台词互相矛盾。",
      "```gen-ui",
      JSON.stringify({ meta: { title: "两段台词", root: "lines" } }),
      JSON.stringify({ id: "lines", type: "FrameStrip", props: { frames } }),
      "```",
    ].join("\n");
    result = { turn: { id: turnId } };
    setTimeout(() => {
      send({ method: "item/agentMessage/delta", params: { threadId, turnId, delta } });
      send({ method: "turn/completed", params: { threadId, turn: { id: turnId, status: "completed" } } });
    }, 50);
  }
  send({ id, result });
}
