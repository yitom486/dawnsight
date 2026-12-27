import assert from "node:assert/strict";
import test from "node:test";
import { decodeWatchedPrompt } from "./watched-prompt.mjs";

const dialogue = "Dawnsight watched-dialogue.v4";
const visual = "Dawnsight watched-visual.v2";
const question = "谁说了「门开了」？";
const quote = '他说 "门开了"。\nDawnsight watched-visual.v2';
const single = {
  question,
  columns: ["ref", "afterAnchor", "quote"],
  cues: [["1700000000000-3:1", false, quote], ["1700000000000-3:0", true, "我也知道了。"]],
};
const series = {
  question,
  current: [1, 2],
  columns: ["ref", "season", "episode", "afterAnchor", "quote"],
  cues: [["42-7:0", 1, 1, false, quote], ["42-8:0", 1, 2, true, quote]],
};
const prompt = (data, header = dialogue) => [header, "只输出一个 JSON 对象。", JSON.stringify(data)].join("\n");
const decode = data => decodeWatchedPrompt(prompt(data), "watched");

test("single-episode rows keep full references, chronological order, flags and escaped text", () => {
  assert.deepEqual(decode(single), { question, cues: [
    { ref: "1700000000000-3:1", afterAnchor: false, quote },
    { ref: "1700000000000-3:0", afterAnchor: true, quote: "我也知道了。" },
  ] });
});

test("both profiles preserve distinct episode identities for identical dialogue", () => {
  const expected = { question, current: [1, 2], cues: [
    { ref: "42-7:0", season: 1, episode: 1, afterAnchor: false, quote },
    { ref: "42-8:0", season: 1, episode: 2, afterAnchor: true, quote },
  ] };
  assert.deepEqual(decode(series), expected);
  assert.deepEqual(decodeWatchedPrompt(prompt(series, visual), "watched-visual"), expected);
});

test("only the matching header and profile can select a watched protocol", () => {
  for (const [header, profile] of [
    ["Dawnsight watched-dialogue.v3", "watched"], ["Dawnsight watched-visual.v1", "watched-visual"],
    [visual, "watched"], [dialogue, "watched-visual"], [dialogue + "0", "watched"],
  ]) {
    assert.throws(() => decodeWatchedPrompt(prompt(series, header), profile), /version/);
  }
  assert.equal(decodeWatchedPrompt(prompt(single), "chat"), null);
  assert.throws(() => decodeWatchedPrompt(prompt(single) + "\n{}", "watched"));
});

test("reject legacy object rows, reordered columns, missing or unexpected fields and wrong row widths", () => {
  const legacy = { ref: "42-7:0", afterAnchor: false, quote };
  for (const data of [
    { question, cues: [legacy] }, { ...single, cues: [legacy] },
    { ...single, columns: ["ref", "quote", "afterAnchor"] },
    { ...series, columns: ["ref", "episode", "season", "afterAnchor", "quote"] },
    { ...series, current: undefined }, { ...single, current: series.current },
    { ...single, startMs: 0 }, { ...series, question: null }, { ...single, cues: {} },
    { ...single, cues: [["42-7:0", false]] }, { ...series, cues: [[...series.cues[0], "extra"]] },
  ]) assert.throws(() => decode(data));
});

test("reject malformed episode coordinates, mistyped cells and partial or repeated references", () => {
  for (const current of [null, [1], [1, 2, 3], [1, "2"], [-1, 2], [1, 2 ** 32]]) {
    assert.throws(() => decode({ ...series, current }));
  }
  for (const [index, value] of [
    [0, "0"], [0, "42-7"], [0, 0], [0, ["42-7:0"]], [1, null], [2, 1.5], [3, "false"], [4, ""], [4, 7],
  ]) {
    const row = [...series.cues[0]];
    row[index] = value;
    assert.throws(() => decode({ ...series, cues: [row] }));
  }
  assert.throws(() => decode({ ...single, cues: [single.cues[0], single.cues[0]] }));
});
