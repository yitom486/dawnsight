// Deterministic Codex App Server peer. No authentication or network is used.
import assert from "node:assert/strict";
import { createInterface } from "node:readline";

assert.equal(process.argv[2], "app-server", "native Codex must start in app-server mode");

const threadId = "native-steer-fixture-thread";
const turnId = "native-steer-fixture-turn";
const send = (payload) => process.stdout.write(JSON.stringify(payload) + "\n");
const notice = (method, params) => send({ jsonrpc: "2.0", method, params });
let active = false;

for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) continue;
  let result = {};
  switch (method) {
    case "initialize":
      result = { userAgent: "native-codex-fixture/1.0.0", serverInfo: { name: "native-codex-fixture", version: "1.0.0" } };
      break;
    case "model/list":
      result = { data: ["text", "av"].map((model) => ({
        model, id: model, displayName: model, description: model,
        inputModalities: model === "av" ? ["text", "audio"] : ["text"],
        isDefault: model === "text", hidden: false,
        supportedReasoningEfforts: [{ reasoningEffort: "low", description: "low" }],
        defaultReasoningEffort: "low",
      })) };
      break;
    case "account/read":
      result = { requiresOpenaiAuth: false };
      break;
    case "thread/start":
      result = {
        thread: { id: threadId, cwd: params.cwd },
        model: params.model || "text",
        sandbox: { type: params.sandbox === "workspace-write" ? "workspaceWrite" : "readOnly" },
        approvalPolicy: params.approvalPolicy,
      };
      break;
    case "thread/unsubscribe":
      result = { status: "unsubscribed" };
      break;
    case "turn/start":
      assert.equal(active, false);
      assert.equal(params.threadId, threadId);
      if (params.input[0].text === "listen") {
        assert.equal(params.model, "av");
        assert.deepEqual(params.input.map(item => item.type), ["text", "audio"]);
        const { url } = params.input[1];
        assert.ok(url.startsWith("data:audio/wav;base64,"));
        const wav = Buffer.from(url.split(",")[1], "base64");
        assert.equal(wav.length, 44 + 4000 * 2);
        assert.equal(wav.toString("ascii", 0, 4), "RIFF");
        assert.equal(wav.readUInt32LE(24), 16000);
        result = { turn: { id: "audio-turn", status: "inProgress" } };
        setTimeout(() => notice("turn/completed", {
          threadId, turn: { id: "audio-turn", status: "completed" },
        }), 10);
        break;
      }
      assert.deepEqual(params.input.map(item => item.type), ["text"]);
      active = true;
      result = { turn: { id: turnId, status: "inProgress" } };
      setTimeout(() => notice("item/agentMessage/delta", { threadId, turnId, itemId: "msg-1", delta: "STEER_READY" }), 30);
      break;
    case "turn/steer":
      assert.equal(active, true);
      assert.equal(params.threadId, threadId);
      assert.equal(params.expectedTurnId, turnId);
      assert.equal(params.input[0].text, "only this chapter");
      active = false;
      result = { turnId };
      setTimeout(() => {
        notice("item/agentMessage/delta", { threadId, turnId, itemId: "msg-2", delta: "STEER_APPLIED" });
        notice("turn/completed", { threadId, turn: { id: turnId, status: "completed" } });
      }, 30);
      break;
    case "turn/interrupt":
      assert.fail("steering must never interrupt the current turn");
  }
  send({ jsonrpc: "2.0", id, result });
}
