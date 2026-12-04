// Use the compiled application sidecar and a local ACP fixture (no credentials).
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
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
const child = spawn(binary, [], { stdio: ["pipe", "pipe", "inherit"], windowsHide: true });
const exit = new Promise((resolve) => child.once("close", resolve));
const notes = [];
const pending = new Map();
let next = 0;
const stop = new AbortController();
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
  assert.ok((await call("runtimes/list")).runtimes.some((runtime) => runtime.id === "codex-native"));
  const connect = () => call("client/connect", {
    runtime: "custom", workspaceRoot: workspace,
    customCommand: process.execPath, customArgs: [fixture, join(workspace, "fixture.ndjson")],
  });
  assert.equal((await connect()).status, "connected");
  const opened = await call("session/open", { mcpServers: [] });
  assert.equal(opened.restoreMethod, "new");
  assert.ok(opened.configOptions.some((opt) => opt.id === "model"));
  const prompt = (sessionId) => call("session/prompt", { sessionId, promptText: "fixture ping", timeoutMs: 5000 });
  assert.equal((await prompt(opened.sessionId)).result.stopReason, "end_turn");
  assert.ok(notes.some((n) => n.method === "session/update" && n.params.update?.content?.text === "ENGINE_OK"));
  await call("client/disconnect");
  assert.equal((await call("status/get")).connected, false);
  assert.equal((await connect()).status, "connected");
  const resumed = await call("session/open", { resumeSessionId: opened.sessionId, mcpServers: [] });
  assert.equal(resumed.restoreMethod, "resume");
  assert.equal(resumed.sessionId, opened.sessionId);
  assert.equal((await prompt(resumed.sessionId)).result.stopReason, "end_turn");
  await call("client/disconnect");
  console.log(`ACP sidecar ${version}: initialize, prompt, reconnect and resume passed`);
} finally {
  lines.close();
  child.kill();
  await exit;
  rmSync(workspace, { recursive: true, force: true });
}
