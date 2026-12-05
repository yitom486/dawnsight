// Deterministic Claude Code stream-json peer, with no network or login.
import assert from "node:assert/strict";
import { createInterface } from "node:readline";

if (process.argv.includes("--help")) {
  console.log("--input-format --output-format --verbose --include-partial-messages");
  process.exit(0);
}
const send = (frame) => process.stdout.write(JSON.stringify(frame) + "\n");
const emitText = (sessionId, text) => send({
  type: "stream_event", session_id: sessionId,
  event: { type: "content_block_delta", delta: { type: "text_delta", text } },
});
let session = null;
for await (const line of createInterface({ input: process.stdin })) {
  const frame = JSON.parse(line);
  if (frame.type === "control_request") {
    send({
      type: "control_response",
      response: {
        request_id: frame.request_id, subtype: "success",
        response: frame.request.subtype === "initialize" ? { version: "fixture", model: "claude-fixture" } : {},
      },
    });
  } else if (frame.type === "user") {
    const text = frame.message.content.find((part) => part.type === "text")?.text;
    if (!session) {
      assert.equal(text, "start");
      session = frame.session_id;
      send({ type: "rate_limit_event", session_id: session, rate_limit_info: { status: "allowed_warning", rateLimitType: "five_hour" } });
      emitText(session, "CLAUDE_STEER_READY");
    } else {
      assert.equal(frame.session_id, session);
      assert.equal(text, "only this chapter");
      emitText(session, "CLAUDE_STEER_APPLIED");
      send({ type: "result", subtype: "success", session_id: session });
      session = null;
    }
  }
}
