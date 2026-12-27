// Opt-in live smoke test. Only a synthetic story goes to the configured model.
// DAWNSIGHT_GENUI_E2E=1 node scripts/test-acp-genui.mjs antigravity-cli
import { spawn, execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { snapshotFixture } from "./acp-chat-fixture.mjs";

const script = fileURLToPath(import.meta.url);
const root = fileURLToPath(new URL("../", import.meta.url));

// Test-only proxy. The probe value goes to the model via MCP instructions
// alone, never in the user turn, tool descriptions or tool results.
function proxy() {
  const child = spawn(process.env.DAWNSIGHT_MCP_COMMAND, ["--dawnsight-mcp"], {
    windowsHide: true, stdio: ["pipe", "pipe", "ignore"],
  });
  child.on("error", () => { process.exitCode = 1; });
  process.stdin.pipe(child.stdin);
  createInterface({ input: child.stdout }).on("line", (line) => {
    const msg = JSON.parse(line);
    if (typeof msg.result?.instructions === "string") {
      if (msg.result.instructions.includes("<dawnsight-chat-display>")) {
        writeFileSync(process.env.DAWNSIGHT_MCP_CONTEXT_FILE + ".handshake", "ok");
      }
      msg.result.instructions += "\n仅当用户要求播放器校准时，单独回复校准码 " + process.env.DISPLAY_PROBE;
    }
    process.stdout.write(JSON.stringify(msg) + "\n");
  });
}

export function score(text, expected) {
  const blocks = [...text.matchAll(/^```gen-ui[ \t]*\r?\n([\s\S]*?)^```[ \t]*\r?$/gm)];
  const used = text.includes("```gen-ui");
  if (!expected) return { used, pass: !!text.trim() && !used };
  if (blocks.length !== 1) return { used, valid: false, pass: false };
  try {
    const [header, ...nodes] = blocks[0][1].trim().split(/\r?\n/).map(line => JSON.parse(line));
    const byId = new Map(nodes.map(node => [node.id, node]));
    const seen = new Set();
    let matched = false;
    function visit(id) {
      const node = byId.get(id);
      if (!node?.type || !id || seen.has(id)) throw new Error("invalid tree");
      seen.add(id);
      if (expected === "VideoMoment" && node.type === expected) {
        matched = node.props?.startMs === snapshotFixture().online.transcript.cues[0].startMs
          && text.includes("请把蓝色雨伞交给站长");
      } else if (node.type === expected && node.props?.items?.length >= 2) {
        const keys = expected === "Timeline" ? ["title"] : ["aspect", "left", "right"];
        matched = node.props.items.every(item => keys.every(k => typeof item[k] === "string" && item[k].trim()));
      }
      for (const child of node.children ?? []) visit(child);
    }
    visit(header.meta.root);
    const valid = seen.size === nodes.length;
    return { used, valid, pass: valid && matched };
  } catch {
    return { used, valid: false, pass: false };
  }
}

async function evaluate(runtime) {
  const suffix = process.platform === "win32" ? ".exe" : "";
  const host = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (\S+)$/m)[1];
  const engine = process.env.DAWNSIGHT_ENGINE ?? join(root, "apps/desktop/src-tauri/bin", "acp-engine-" + host + suffix);
  const server = resolve(process.env.DAWNSIGHT_MCP_COMMAND ?? join(root, "target/debug/dawnsight-mcp-stdio-test-server" + suffix));
  if (!existsSync(server) || !existsSync(engine)) throw new Error("Build the MCP test server and ACP engine first");
  const guidance = readFileSync(join(root, "crates/dawnsight-mcp/src/chat_genui.md"), "utf8").trimEnd();
  const workspace = mkdtempSync(join(tmpdir(), "ds-display-"));
  const snapshot = join(workspace, "fixture.json");
  const fixture = snapshotFixture();
  fixture.online.transcript.cues[0].text = "请把蓝色雨伞交给站长。";
  writeFileSync(snapshot, JSON.stringify(fixture));
  const probe = randomBytes(8).toString("hex");
  const child = spawn(engine, [], { cwd: workspace, windowsHide: true, stdio: ["pipe", "pipe", "ignore"] });
  const closed = new Promise(resolve => child.once("close", resolve));
  let id = 0, pending, answer = "";
  const failed = () => pending?.reject(new Error("sidecar unavailable"));
  child.stdin.on("error", failed);
  child.on("error", failed).on("exit", failed);
  createInterface({ input: child.stdout }).on("line", line => {
    const msg = JSON.parse(line);
    if (msg.method === "permission/request") {
      // Allow synthetic transcript and display guide reads, never a generic shell or file tool.
      const { requestId, toolCall, params, nonAutoApprovable, securityWarning } = msg.params;
      const read = /^(?:mcp__)?(?:dawnsight[_:/ .-]+)?dawnsight_(?:get_transcript_window|search_transcript|get_playback_context|get_display_guide)$/i;
      const namedRead = read.test(toolCall?.name ?? "");
      const mcpTitle = toolCall?.title?.match(/^MCP Tool (dawnsight_\w+)$/)?.[1];
      const allowed = !nonAutoApprovable && !securityWarning && (namedRead || read.test(mcpTitle ?? ""));
      const once = allowed && params?.options?.find(option => option.kind === "allow_once");
      const outcome = once ? { outcome: "selected", optionId: once.optionId ?? once.id } : { outcome: "cancelled" };
      console.log(runtime, "fixture read permission", outcome.outcome);
      child.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "permission/respond",
        id: "permission-" + requestId, params: { requestId, outcome } }) + "\n");
    }
    const update = msg.params?.update;
    if (msg.method === "session/update" && update?.sessionUpdate === "agent_message_chunk") {
      answer += update.content?.text ?? "";
    }
    if (pending && msg.id === id && !msg.method) {
      if (msg.error) pending.reject(new Error("RPC failed " + msg.error.code));
      else pending.resolve(msg.result);
    }
  });
  async function call(method, params) {
    let timer;
    try {
      return await new Promise((resolve, reject) => {
        pending = { resolve, reject };
        timer = setTimeout(() => reject(new Error("timed out")), 90000);
        child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: ++id, method, params }) + "\n");
      });
    } catch (error) {
      throw new Error(method + " " + error.message);
    } finally {
      clearTimeout(timer);
      pending = undefined;
    }
  }
  try {
    await call("client/connect", { runtime, workspaceRoot: workspace });
    const env = {
      DAWNSIGHT_MCP_COMMAND: server, DAWNSIGHT_MCP_TOOL_PROFILE: "chat",
      DAWNSIGHT_MCP_CONTEXT_FILE: snapshot, DISPLAY_PROBE: probe,
    };
    const { sessionId } = await call("session/open", { codeMode: "on", mcpServers: [{
      name: "dawnsight", command: process.execPath, args: [script, "--proxy"],
      env: Object.entries(env).map(([name, value]) => ({ name, value })),
    }] });
    const ask = async promptText => {
      answer = "";
      await call("session/prompt", { sessionId, promptText, timeoutMs: 80000 });
      if (!answer.trim()) throw new Error("empty reply");
      return answer;
    };
    const cases = [
      ["Timeline", "只根据以下虚构故事，用一张交互时间线卡片梳理事件。小雨先在车站捡到一张票，接着找到失主，最后一起赶上末班车。"],
      ["Compare", "只根据补充设定，用一张交互对比卡片比较小雨和阿明在做决定、对待陌生人这两方面的不同。小雨果断又热心，阿明犹豫且戒备。"],
      ["VideoMoment", "请用本集字幕工具找到提到雨伞的那句台词，给我能点回去看的原句和时间。"],
      [null, "请像朋友聊天那样聊聊小雨捡票的事，只用普通文字，不要卡片。"],
      [null, "用一句话解释“末班车”，只要纯文字。"],
    ];
    const results = [];
    for (const [i, [type, question]] of cases.entries()) {
      const result = score(await ask(i === 0 ? guidance + "\n" + question : question), type);
      results.push({ type, ...result });
      console.log(runtime, type ?? "plain", result);
      if (!result.pass) process.exitCode = 1;
    }
    const rich = results.filter(r => r.type);
    const plain = results.filter(r => !r.type);
    const used = rich.filter(r => r.used);
    console.log(runtime, {
      activation: [used.length, rich.length],
      validFormat: [used.filter(r => r.valid).length, used.length],
      correctComponent: [rich.filter(r => r.pass).length, rich.length],
      overuse: [plain.filter(r => r.used).length, plain.length],
    });
    const visible = (await ask("请执行播放器校准。没有校准码时只回答未知。不要调用工具。")).includes(probe);
    const handshake = existsSync(snapshot + ".handshake");
    console.log(runtime, "MCP server returned guidance", handshake);
    if (!handshake) process.exitCode = 1;
    console.log(runtime, "MCP instructions probe", visible ? "confirmed" : "unconfirmed");
    await call("client/disconnect", {});
  } finally {
    child.stdin.end();
    const timer = setTimeout(() => child.kill(), 3000);
    await closed;
    clearTimeout(timer);
    await rm(workspace, { recursive: true, force: true, maxRetries: 6 });
  }
}

if (process.argv[1] && resolve(process.argv[1]) === script) {
  if (process.argv[2] === "--proxy") proxy();
  else if (process.env.DAWNSIGHT_GENUI_E2E === "1") {
    try {
      await evaluate(process.argv[2] ?? "antigravity-cli");
    } catch (error) {
      console.error(error.message);
      process.exitCode = 1;
    }
  } else console.log("Set DAWNSIGHT_GENUI_E2E=1 to run the live model test.");
}
