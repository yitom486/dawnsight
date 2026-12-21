// A real ACP stdio Agent fixture: raw configOptions, no login/network/model calls.
import { createInterface } from "node:readline";
import { appendFileSync } from "node:fs";
const [log, mode] = process.argv.slice(2);
let model = "fixture-model";
let effort = "high";
let pendingQuestion = null;
let pendingPermission = null;
function configOptions() {
  const levels = model === "fixture-model-3" ? [] : model === "fixture-model-2" ? ["medium", "max"] : ["low", "high"];
  return [
    { id: "model", name: "Model", category: "model", type: "select", currentValue: model,
      options: ["fixture-model", "fixture-model-2", "fixture-model-3"].map((value) => ({ value, name: value })) },
    ...(levels.length ? [{ id: model === "fixture-model-2" ? "effort" : "variant", name: "Thinking variant", category: "thought_level", type: "select", currentValue: effort,
      options: levels.map((value) => ({ value, name: value })) }] : []),
  ];
}
function send(message) {
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
}
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params, result: answer } = JSON.parse(line);
  if (id === "fixture-permission" && !method && pendingPermission) {
    const { promptId, sessionId } = pendingPermission;
    pendingPermission = null;
    send({ method: "session/update", params: { sessionId, update: {
      sessionUpdate: "agent_message_chunk", content: { type: "text", text: "DECISION:" + answer?.outcome?.optionId },
    } } });
    send({ id: promptId, result: { stopReason: "end_turn" } });
    continue;
  }
  if (method === "session/prompt" && params.prompt?.some((block) => block.text === "fixture approval")) {
    pendingPermission = { promptId: id, sessionId: params.sessionId };
    send({ id: "fixture-permission", method: "session/request_permission", params: {
      sessionId: params.sessionId, toolCall: { toolCallId: "check-approval", title: "Fixture read", kind: "read" },
      options: [
        { optionId: "yes", name: "Allow once", kind: "allow_once" },
        { optionId: "no", name: "Reject once", kind: "reject_once" },
      ],
    } });
    continue;
  }
  if (id === "fixture-question" && !method && pendingQuestion) {
    const { promptId, sessionId } = pendingQuestion;
    pendingQuestion = null;
    send({ method: "session/update", params: { sessionId, update: {
      sessionUpdate: "agent_message_chunk", content: { type: "text", text: "ANSWER:" + (answer?.content?.topic ?? answer?.action) },
    } } });
    send({ id: promptId, result: { stopReason: "end_turn" } });
    continue;
  }
  if (method === "session/prompt" && params.prompt?.some((block) => block.text === "fixture question")) {
    pendingQuestion = { promptId: id, sessionId: params.sessionId };
    send({ id: "fixture-question", method: "elicitation/create", params: {
      sessionId: params.sessionId, mode: "form", message: "Which subtitle track?",
      requestedSchema: { type: "object", properties: { topic: { type: "string", title: "Track" } }, required: ["topic"] },
    } });
    continue;
  }
  appendFileSync(log, JSON.stringify({ method, params }) + "\n");
  if (id === undefined) continue;
  let result = {};
  if (method === "initialize") result = { protocolVersion: 1, agentInfo: { name: "fixture", version: "1" }, agentCapabilities: { loadSession: false, sessionCapabilities: { resume: {}, delete: {} } }, authMethods: [] };
  if (method === "initialize" && mode === "av") {
    result.agentCapabilities.promptCapabilities = { image: true, audio: true };
  }
  if (method === "initialize" && mode === "ptc") {
    result.agentCapabilities._meta = { toolsMode: { values: ["native", "ptc"] } };
  }
  if (method === "session/prompt") {
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", method: "session/update", params: {
      sessionId: params.sessionId, update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "ENGINE_OK" } },
    } }) + "\n");
    result = { stopReason: "end_turn" };
  }
  if (method === "session/resume") result = { configOptions: configOptions() };
  if (method === "session/new") result = { sessionId: "raw-acp-config-fixture", configOptions: configOptions() };
  if (method === "session/set_config_option") {
    const option = configOptions().find((option) => option.id === params.configId);
    if (!option?.options.some((entry) => entry.value === params.value)) {
      process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, error: { code: -32602, message: "fixture rejects unadvertised config" } }) + "\n");
      continue;
    }
    if (params.configId === "model") { model = params.value; effort = model === "fixture-model-2" ? "medium" : "high"; }
    else if (params.configId === "variant" || params.configId === "effort") effort = params.value;
    result = { configOptions: configOptions() };
  }
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, result }) + "\n");
}
