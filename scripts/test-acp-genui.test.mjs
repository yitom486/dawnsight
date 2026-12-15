import assert from "node:assert/strict";
import test from "node:test";
import { score } from "./test-acp-genui.mjs";

function card(...nodes) {
  return ["```gen-ui", ...[{ meta: { root: "r" } }, ...nodes].map(node => JSON.stringify(node)), "```"].join("\n");
}

test("scores the requested component only when reachable with supported data", () => {
  const events = { id: "e", type: "Timeline", props: { items: [{ title: "出发" }, { title: "抵达" }] } };
  const answer = card({ id: "r", type: "Stack", children: ["e"] }, events);
  assert.deepEqual(score(answer, "Timeline"), { used: true, valid: true, pass: true });
  assert.equal(score(answer, "Compare").pass, false);
  assert.equal(score(card(events), "Timeline").valid, false);
  assert.equal(score(card({ id: "r", type: "Stack", children: ["r"] }), "Timeline").valid, false);
  assert.equal(score("```gen-ui\ninvalid\n```", "Timeline").valid, false);
  assert.equal(score(answer, null).pass, false);
  assert.equal(score("末班车是当天最后一班车。", null).pass, true);
});

test("the playback time must match the synthetic subtitle, not the prompt example", () => {
  const moment = startMs => card({ id: "r", type: "VideoMoment", props: { startMs, quote: "请把蓝色雨伞交给站长。" } });
  assert.equal(score(moment(59000), "VideoMoment").pass, true);
  assert.equal(score(moment(125000), "VideoMoment").pass, false);
});
