// Use the compiled application sidecar and a local ACP fixture (no credentials).
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { createInterface } from "node:readline";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const version = require("../package.json").devDependencies["@yitom/acp-client"];
const host = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (\S+)$/m)[1];
const suffix = process.platform === "win32" ? ".exe" : "";
const binary = process.argv[2] ?? fileURLToPath(new URL(
  `../apps/desktop/src-tauri/bin/acp-engine-${host}${suffix}`, import.meta.url,
));
const workspace = mkdtempSync(join(tmpdir(), "dawnsight-sidecar-"));
const fixture = fileURLToPath(new URL("../apps/desktop/src-tauri/tests/fixtures/config-acp-agent.mjs", import.meta.url));
const env = { ...process.env };
const nativeSteeringFixtureAvailable = process.platform !== "win32";
if (nativeSteeringFixtureAvailable) {
  const codexFixture = fileURLToPath(new URL("../apps/desktop/src-tauri/tests/fixtures/native-codex-steer.mjs", import.meta.url));
  const shQuote = (value) => `'${value.replaceAll("'", "'\\''")}'`;
  writeFileSync(join(workspace, "codex"), `#!/bin/sh\nexec ${shQuote(process.execPath)} ${shQuote(codexFixture)} "$@"\n`, { mode: 0o700 });
  const claudeFixture = fileURLToPath(new URL("../apps/desktop/src-tauri/tests/fixtures/native-claude-stream.mjs", import.meta.url));
  writeFileSync(join(workspace, "claude"), `#!/bin/sh\nexec ${shQuote(process.execPath)} ${shQuote(claudeFixture)} "$@"\n`, { mode: 0o700 });
  env.CLAUDE_CONFIG_DIR = join(workspace, "claude-home");
  env.ANTHROPIC_API_KEY = "";
  env.PATH = `${workspace}${delimiter}${env.PATH ?? ""}`;
  env.CODEX_HOME = join(workspace, "codex-home");
  env.CODEX_API_KEY = "";
  env.OPENAI_API_KEY = "";
}
const child = spawn(binary, [], { stdio: ["pipe", "pipe", "inherit"], windowsHide: true, env });
const exit = new Promise((resolve) => child.once("close", resolve));
const notes = [];
const pending = new Map();
let next = 0;
const stop = new AbortController();
async function waitNotice(method, matches = () => true) {
  for (let n = 0; n < 200; n++) {
    if (stop.signal.aborted) throw stop.signal.reason;
    const index = notes.findIndex((note) => note.method === method && matches(note.params));
    if (index >= 0) return notes.splice(index, 1)[0];
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  throw new Error(`Timed out: ${method}`);
}
const rejectPending = (error) => {
  stop.abort(error);
  for (const request of pending.values()) request.reject(error);
};
child.on("error", rejectPending);
child.on("exit", (code) => rejectPending(new Error(`Sidecar exited (${code})`)));
const lines = createInterface({ input: child.stdout });
lines.on("line", (line) => {
  const message = JSON.parse(line);
  if (message.method) notes.push(message);
  const request = pending.get(message.id);
  if (request) {
    if (message.error) request.reject(new Error(JSON.stringify(message.error)));
    else request.resolve(message.result);
  }
});
async function call(method, params = {}) {
  const id = ++next;
  if (stop.signal.aborted) throw stop.signal.reason;
  try {
    return await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`Timed out: ${method}`)), 20_000);
      pending.set(id, {
        resolve: (value) => { clearTimeout(timer); resolve(value); },
        reject: (error) => { clearTimeout(timer); reject(error); },
      });
      child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
    });
  } finally {
    pending.delete(id);
  }
}

try {
  assert.equal((await call("ping")).message, "pong");
  assert.equal(notes.find((n) => n.method === "ready")?.params.version, version);
  const advertised = await waitNotice("dawnsight/runtime_capabilities");
  assert.ok(advertised.params.steering.includes("codex-native"));
  assert.ok(advertised.params.steering.includes("claude-native"));
  assert.ok(!advertised.params.steering.includes("codex-acp"));
  assert.ok((await call("runtimes/list")).runtimes.some((runtime) => runtime.id === "codex-native"));
  const connect = (mode = "native") => call("client/connect", {
    runtime: "custom", workspaceRoot: workspace, hostCapabilities: { elicitation: { form: true, url: true } },
    customCommand: process.execPath, customArgs: [fixture, join(workspace, "fixture.ndjson"), mode],
  });
  assert.equal((await connect()).status, "connected");
  const opened = await call("session/open", { mcpServers: [], codeMode: "on" });
  const openedModes = () => readFileSync(join(workspace, "fixture.ndjson"), "utf8").trim().split("\n")
    .map((line) => JSON.parse(line))
    .filter((row) => row.method === "session/new" || row.method === "session/resume")
    .map((row) => row.params._meta?.toolsMode);
  assert.deepEqual(openedModes(), [undefined]);
  assert.equal(opened.restoreMethod, "new");
  assert.ok(opened.configOptions.some((opt) => opt.id === "model"));
  const prompt = (sessionId) => call("session/prompt", { sessionId, promptText: "fixture ping", timeoutMs: 5000 });
  assert.equal((await prompt(opened.sessionId)).result.stopReason, "end_turn");
  assert.ok(notes.some((n) => n.method === "session/update" && n.params.update?.content?.text === "ENGINE_OK"));
  const waiting = call("session/prompt", { sessionId: opened.sessionId, promptText: "fixture question", timeoutMs: 10000 });
  try {
    const question = (await waitNotice("elicitation/request")).params;
    assert.equal(question.mode, "form");
    assert.equal(question.params.requestedSchema.properties.topic.title, "Track");
    await call("elicitation/respond", { requestId: question.requestId, response: { action: "accept", content: { topic: "Japanese" } } });
    assert.equal((await waiting).result.stopReason, "end_turn");
    assert.ok(notes.some((n) => n.method === "session/update" && n.params.update?.content?.text === "ANSWER:Japanese"));
  } finally {
    void waiting.catch(() => {});
  }
  await call("client/disconnect");
  assert.equal((await call("status/get")).connected, false);
  assert.equal((await connect()).status, "connected");
  const resumed = await call("session/open", { resumeSessionId: opened.sessionId, mcpServers: [] });
  assert.equal(resumed.restoreMethod, "resume");
  assert.equal(resumed.sessionId, opened.sessionId);
  assert.equal((await prompt(resumed.sessionId)).result.stopReason, "end_turn");
  await call("client/disconnect");
  await connect("av");
  const av = await call("session/open", { mcpServers: [], codeMode: "off" });
  assert.equal(av.capabilities.audioPromptSupport, "supported");
  assert.equal(av.capabilities.imagePrompts, true);
  const sound = { type:"audio", mimeType:"audio/wav", data:"UklGRg==" };
  await call("session/prompt", { sessionId:av.sessionId, promptText:"fixture AV", images:[{mimeType:"image/jpeg",data:"/9j/2Q=="}], blocks:[sound] });
  const sent = readFileSync(join(workspace,"fixture.ndjson"),"utf8").trim().split("\n")
    .map(line=>JSON.parse(line)).filter(row=>row.method==="session/prompt").at(-1).params.prompt;
  assert.deepEqual(sent.map(block=>block.type), ["text","image","audio"]);
  assert.deepEqual(sent[2], sound);
  await call("client/disconnect");
  await connect("ptc");
  const ptc = await call("session/open", { mcpServers: [], codeMode: "on" });
  assert.equal(openedModes().at(-1), "ptc");
  await call("client/disconnect");
  await connect("ptc");
  await call("session/open", { resumeSessionId: ptc.sessionId, mcpServers: [], codeMode: "on" });
  assert.equal(openedModes().at(-1), "ptc");
  await call("client/disconnect");
  console.log(`ACP sidecar ${version}: initialize, prompt, elicitation, reconnect and resume passed`);
  if (nativeSteeringFixtureAvailable) {
    await call("client/disconnect");
    assert.equal((await call("client/connect", { runtime: "codex-native", workspaceRoot: workspace })).status, "connected");
    const { sessionId, capabilities } = await call("session/open", {});
    assert.equal(capabilities.audioPromptSupport, "unsupported");
    for (const value of ["av", "text"]) {
      const selected = await call("session/set_config", { sessionId, configId: "model", value });
      assert.equal(selected.capabilities.audioPromptSupport, value === "av" ? "supported" : "unsupported");
      assert.equal(selected.capabilities.audioPrompts, value === "av");
    }
    await assert.rejects(call("session/steer", { sessionId, promptText: "not yet" }), /no steerable turn/i);
    const current = call("session/prompt", { sessionId, promptText: "start" });
    await waitNotice("session/update", (params) => params.update?.content?.text === "STEER_READY");
    await call("session/steer", { sessionId, promptText: "only this chapter" });
    await waitNotice("session/update", (params) => params.update?.content?.text === "STEER_APPLIED");
    assert.equal((await current).result.stopReason, "end_turn");
    await assert.rejects(call("session/steer", { sessionId, promptText: "too late" }), /no steerable turn/i);
    await call("client/disconnect");
    console.log("Native Codex fixture: steering stayed within one turn; inactive turn rejected");
    assert.equal((await call("client/connect", { runtime: "claude-native", workspaceRoot: workspace })).status, "connected");
    const claude = await call("session/open", {});
    const claudeTurn = call("session/prompt", { sessionId: claude.sessionId, promptText: "start" });
    await waitNotice("session/update", (params) => params.sessionId === claude.sessionId && params.update?.kind === "quota");
    await waitNotice("session/update", (params) => params.update?.content?.text === "CLAUDE_STEER_READY");
    await call("session/steer", { sessionId: claude.sessionId, promptText: "only this chapter" });
    await waitNotice("session/update", (params) => params.update?.content?.text === "CLAUDE_STEER_APPLIED");
    assert.equal((await claudeTurn).result.stopReason, "end_turn");
    await call("client/disconnect");
    console.log("Native Claude fixture: stream-json quota and steering roundtrip passed");

  }
} finally {
  lines.close();
  child.kill();
  await exit;
  rmSync(workspace, { recursive: true, force: true });
}
